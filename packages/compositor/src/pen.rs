//! The pen (a tablet tool: the screen's own pen on a 2-in-1, or a drawing tablet) and tablet-v2 (zwp_tablet_manager_v2).
//!
//! - **A program that took tablet-v2** (bound the manager and asked for the seat's tablet seat, as GTK, Qt, Krita and
//!   XWayland do) hears the pen as a pen while it is over that program's surface: proximity in and out, the tip down and up,
//!   motion, pressure, tilt, distance (and rotation, the slider and the wheel where the tool has them), the side buttons, the
//!   tool's type (the eraser end is a tool of its own, of type eraser) and a frame after each change. Nothing of the pen
//!   reaches it as the pointer meanwhile: the pointer is drawn where the pen is and leaves the program it was in. The pointer
//!   looks as the program sets it for the tool (zwp_tablet_tool_v2.set_cursor, or cursor-shape-v1's tablet tool device), the
//!   default arrow until it does.
//! - **Any other program**, and the compositor's own parts (title bars, grips, the background), get the pen as the pointer, as
//!   before tablet-v2 was offered: it moves the pointer, its tip is the left button, its first side button the right one and
//!   its second the middle one (`pen_button`), so every program can be used with it.
//!
//! Where the pen goes is chosen as the pointer's would be, by `App::target_under` (stacking.rs): the panels, pop-ups and menus
//! in front, and while the session is locked only the lock screen, so the pen never reaches a program the pointer could not.
//! The choice is made while nothing of the pen is held: once the tip or a side button is down, everything goes where that
//! press went until it is let go (on a tablet-v2 program Smithay's implicit grab keeps it there; as the pointer, the
//! pointer's). The pen stays the pointer while the window switcher is open, while a mouse's button or drag holds the
//! pointer, and while Super is held (Super+drag moves and resizes windows, as with the mouse). A program's own move or
//! resize made with the pen's tip on its window follows the pen until the tip lifts (`ByPen`, grabs.rs).
//!
//! The devices come from libinput (udev.rs, through `on_touch`): a tablet is offered to the programs when it appears and taken
//! back when it goes, a tool when it first comes near. The headless backend makes a pen of its own from its control socket
//! (`pen-in`, `pen-move`, `pen-down`, `pen-up`, `pen-button`, `pen-out`), for the tests.

use smithay::backend::input::{
    AbsolutePositionEvent, ButtonState, Device, DeviceCapability, Event, InputBackend, InputEvent, InputTime, ProximityState,
    TabletToolButtonEvent, TabletToolDescriptor, TabletToolEvent, TabletToolProximityEvent, TabletToolTipEvent, TabletToolTipState,
};
use smithay::input::pointer::{CursorIcon, CursorImageStatus};
use smithay::input::tablet::tool::{
    AxisFrame, ButtonEvent, DownEvent, MotionEvent, ProximityInEvent, ProximityOutEvent, TabletToolHandle, UpEvent,
};
use smithay::input::tablet::{TabletDescriptor, TabletSeatTrait};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Point, Size, SERIAL_COUNTER};

use crate::state::App;

/// The pen's buttons as pointer buttons: BTN_STYLUS (0x14b) the right one, BTN_STYLUS2 (0x14c) the middle one.
pub fn pen_button(code: u32) -> u32 {
    match code {
        0x14b => 0x111,
        0x14c => 0x112,
        c => c,
    }
}

/// What the pen is doing now (one tool near the glass at a time, as a pen and its eraser end are).
#[derive(Default)]
pub struct Pen {
    /// its events go to the program under it through tablet-v2 (else it is the pointer)
    pub tablet: bool,
    /// the tablet-v2 surface it was last over, while nothing was held: a new one starts with the default arrow
    over: Option<WlSurface>,
    /// the tip is down
    tip: bool,
    /// side buttons held
    buttons: u8,
}

impl Pen {
    /// The tip or a side button is down: where the pen goes stays as it is until all are let go.
    fn held(&self) -> bool {
        self.tip || self.buttons > 0
    }
}

/// Where the pen's events go: to a tablet-v2 program (the surface under it and that surface's origin, or None while a press
/// holds it elsewhere), or as the pointer.
enum Route {
    Tablet(Option<(WlSurface, Point<f64, Logical>)>),
    Pointer,
}

/// The tool's axes that changed in a libinput event (pressure and distance from 0 to 1, tilt in degrees).
fn axes<B: InputBackend>(e: &impl TabletToolEvent<B>) -> AxisFrame {
    AxisFrame {
        pressure: e.pressure_has_changed().then(|| e.pressure()),
        distance: e.distance_has_changed().then(|| e.distance()),
        tilt: e.tilt_has_changed().then(|| e.tilt()),
        rotation: e.rotation_has_changed().then(|| e.rotation()),
        slider: e.slider_has_changed().then(|| e.slider_position()),
        wheel: e.wheel_has_changed().then(|| (e.wheel_delta(), e.wheel_delta_discrete())),
    }
}

impl App {
    /// The pen's events from a device (libinput, through `on_touch`; `at` finds libinput's point across the glass in the space
    /// of all screens): true when the event was the pen's. A tablet appearing or going is noted, and false: the device list
    /// takes it too.
    pub fn on_pen<B: InputBackend>(&mut self, event: &InputEvent<B>, at: &dyn Fn(Point<f64, Logical>) -> Point<f64, Logical>) -> bool {
        // libinput gives a point scaled to a size: 1 by 1 gives it from 0 to 1, as the glass is built
        let glass: Size<i32, Logical> = (1, 1).into();
        match event {
            InputEvent::DeviceAdded { device } if device.has_capability(DeviceCapability::TabletTool) => {
                self.tablet_added(&TabletDescriptor::from(device));
                return false;
            }
            InputEvent::DeviceRemoved { device } if device.has_capability(DeviceCapability::TabletTool) => {
                self.tablet_removed(&TabletDescriptor::from(device));
                return false;
            }
            InputEvent::TabletToolAxis { event } => {
                self.pen_motion(&event.tool(), at(event.position_transformed(glass)), axes(event), event.time())
            }
            InputEvent::TabletToolProximity { event } => self.pen_proximity(
                &TabletDescriptor::from(&event.device()),
                &event.tool(),
                at(event.position_transformed(glass)),
                axes(event),
                event.state() == ProximityState::In,
                event.time(),
            ),
            InputEvent::TabletToolTip { event } => self.pen_tip(
                &event.tool(),
                at(event.position_transformed(glass)),
                event.tip_state() == TabletToolTipState::Down,
                event.time(),
            ),
            InputEvent::TabletToolButton { event } => {
                self.pen_side_button(&event.tool(), event.button(), event.button_state(), event.time())
            }
            _ => return false,
        }
        true
    }

    /// A tablet appeared: the programs that took tablet-v2 are told of it.
    pub fn tablet_added(&mut self, tablet: &TabletDescriptor) {
        self.seat.tablet_seat().add_wp_tablet(&self.display_handle, tablet);
    }

    /// A tablet went: the programs are told, and with the last one its tools go too.
    pub fn tablet_removed(&mut self, tablet: &TabletDescriptor) {
        let seat = self.seat.tablet_seat();
        seat.remove_tablet(tablet);
        if seat.count_tablets() == 0 {
            seat.clear_tools();
            self.pen = Pen::default();
        }
    }

    /// The tool came near the glass (`near`) of `tablet` at `pos` (in the space of all screens), or went away.
    pub fn pen_proximity(
        &mut self,
        tablet: &TabletDescriptor,
        desc: &TabletToolDescriptor,
        pos: Point<f64, Logical>,
        axes: AxisFrame,
        near: bool,
        time: InputTime,
    ) {
        let seat = self.seat.tablet_seat();
        if !near {
            let Some(tool) = seat.get_tool(desc) else { return };
            self.input_seen();
            tool.proximity_out(self, &ProximityOutEvent { serial: SERIAL_COUNTER.next_serial(), time });
            tool.frame(self, time);
            if self.pen.tablet {
                // the pointer is the pointer again: the arrow, until it moves into a program that sets its own
                self.pen_look(CursorImageStatus::Named(CursorIcon::Default));
            }
            self.pen = Pen::default();
            return;
        }
        let tablet = seat.get_tablet(tablet).unwrap_or_else(|| seat.add_wp_tablet(&self.display_handle, tablet));
        let dh = self.display_handle.clone();
        let tool = seat.get_tool(desc).unwrap_or_else(|| seat.add_wp_tool(self, &dh, desc));
        // a tool comes near with nothing held
        self.pen.tip = false;
        self.pen.buttons = 0;
        let route = self.pen_route(&tool, pos);
        let event = ProximityInEvent { location: pos, axis: Some(axes), serial: SERIAL_COUNTER.next_serial(), time };
        match route {
            Route::Tablet(focus) => {
                self.pen_cursor_to(pos, time);
                tool.proximity_in(self, focus, tablet, &event);
                tool.frame(self, time);
            }
            Route::Pointer => {
                tool.proximity_in(self, None, tablet, &event);
                tool.frame(self, time);
                self.pointer_to(pos, time);
            }
        }
    }

    /// The tool moved to `pos` and/or its axes changed, over the glass.
    pub fn pen_motion(&mut self, desc: &TabletToolDescriptor, pos: Point<f64, Logical>, axes: AxisFrame, time: InputTime) {
        let Some(tool) = self.seat.tablet_seat().get_tool(desc) else { return };
        let event = MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time };
        match self.pen_route(&tool, pos) {
            Route::Tablet(focus) => {
                self.pen_cursor_to(pos, time);
                // the motion first: a surface the pen comes into hears it come in, then the axes
                tool.motion(self, focus, &event);
                tool.axis(self, axes);
                tool.frame(self, time);
            }
            Route::Pointer => {
                // out of the tablet-v2 program it was over (if it was), before the pointer comes in
                tool.motion(self, None, &event);
                tool.axis(self, axes);
                tool.frame(self, time);
                self.pointer_to(pos, time);
            }
        }
    }

    /// The tip touched the glass (`down`) or lifted, at `pos`.
    pub fn pen_tip(&mut self, desc: &TabletToolDescriptor, pos: Point<f64, Logical>, down: bool, time: InputTime) {
        let Some(tool) = self.seat.tablet_seat().get_tool(desc) else { return };
        let serial = SERIAL_COUNTER.next_serial();
        let route = self.pen_route(&tool, pos);
        self.pen.tip = down;
        match route {
            Route::Tablet(_) => {
                self.input_seen();
                if down {
                    // the keyboard and the front for what the tip touched, as a click gives them
                    self.focus_at(pos, serial);
                    tool.down(self, &DownEvent { serial, time });
                } else {
                    tool.up(self, &UpEvent { serial, time });
                }
                tool.frame(self, time);
            }
            Route::Pointer => {
                // the tool's own state follows (no program hears it), so that it is right if the pen moves onto a tablet-v2
                // program once lifted
                if down {
                    tool.down(self, &DownEvent { serial, time });
                } else {
                    tool.up(self, &UpEvent { serial, time });
                }
                tool.frame(self, time);
                self.pointer_to(pos, time);
                self.button(0x110, if down { ButtonState::Pressed } else { ButtonState::Released }, time);
            }
        }
    }

    /// A side button of the tool (a kernel code: BTN_STYLUS, BTN_STYLUS2) went down or up.
    pub fn pen_side_button(&mut self, desc: &TabletToolDescriptor, button: u32, state: ButtonState, time: InputTime) {
        let Some(tool) = self.seat.tablet_seat().get_tool(desc) else { return };
        let pos = tool.current_location().unwrap_or(self.pointer_location);
        let route = self.pen_route(&tool, pos);
        self.pen.buttons = match state {
            ButtonState::Pressed => self.pen.buttons.saturating_add(1),
            ButtonState::Released => self.pen.buttons.saturating_sub(1),
        };
        let event = ButtonEvent { serial: SERIAL_COUNTER.next_serial(), button, state, time };
        tool.button(self, &event);
        tool.frame(self, time);
        match route {
            Route::Tablet(_) => self.input_seen(),
            Route::Pointer => self.button(pen_button(button), state, time),
        }
    }

    /// Where the pen goes at `pos`. While nothing is held this is chosen anew, and the pointer's look follows a change: the
    /// default arrow when the pen comes into a tablet-v2 program (until it sets its own) or goes back to being the pointer.
    fn pen_route(&mut self, tool: &TabletToolHandle<App>, pos: Point<f64, Logical>) -> Route {
        let target = self.pen_target(tool, pos);
        if self.pen.held() {
            return if self.pen.tablet { Route::Tablet(target) } else { Route::Pointer };
        }
        let surface = target.as_ref().map(|(s, _)| s);
        if self.pen.tablet != target.is_some() || (target.is_some() && self.pen.over.as_ref() != surface) {
            self.pen_look(CursorImageStatus::Named(CursorIcon::Default));
        }
        self.pen.tablet = target.is_some();
        if self.pen.over.as_ref() != surface {
            self.pen.over = surface.cloned();
        }
        match target {
            Some(t) => Route::Tablet(Some(t)),
            None => Route::Pointer,
        }
    }

    /// The surface under `pos` and its origin, when its program has the tool through tablet-v2 and the pen may go to it: not
    /// while the window switcher is open, a mouse's button or a drag holds the pointer, or Super is held (Super+drag).
    fn pen_target(&self, tool: &TabletToolHandle<App>, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.switcher.is_some() || self.pointer_drag.is_some() || self.pointer.is_grabbed() || self.keyboard.modifier_state().logo {
            return None;
        }
        let (focus, origin) = self.target_under(pos)?;
        let surface = focus.surface();
        let client = self.display_handle.get_client(surface.id()).ok()?;
        tool.client_tools(&client).next().is_some().then(|| (surface.clone(), origin))
    }

    /// The pointer's look while the pen is over a tablet-v2 program (a program's own for the tool, or the arrow): only then,
    /// and not over a drag's closed hand.
    pub fn pen_look(&mut self, image: CursorImageStatus) {
        if self.pointer_drag.is_some() {
            return;
        }
        self.show_cursor(image);
    }

    /// Nothing of the session may hear the pen now (the screen locked): every tool near the glass leaves the program it is
    /// over, a press held on it included (that program is told the tip lifted). The next motion finds what is under it anew.
    pub fn pen_leaves_programs(&mut self) {
        let time = InputTime::now();
        for tool in self.seat.tablet_seat().get_tools().into_values() {
            let (Some(location), Some(_)) = (tool.current_location(), tool.current_tablet()) else { continue };
            let serial = SERIAL_COUNTER.next_serial();
            // no focus to go back to once the press's grab is gone, then the grab ended (it sends the program the lift)
            tool.motion(self, None, &MotionEvent { location, serial, time });
            if tool.is_grabbed() {
                tool.unset_grab(self, serial, time);
            }
            tool.frame(self, time);
        }
        self.pen.over = None;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pens_buttons_are_the_right_and_middle_ones() {
        assert_eq!(super::pen_button(0x14b), 0x111);
        assert_eq!(super::pen_button(0x14c), 0x112);
        assert_eq!(super::pen_button(0x110), 0x110);
    }
}
