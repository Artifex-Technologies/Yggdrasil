//! The pen (a tablet tool: the screen's own pen on a 2-in-1, or a drawing tablet) and tablet-v2 (zwp_tablet_manager_v2).
//!
//! The pen moves the pointer: it is drawn where the pen is, and what is under it is found as for the mouse (`App::pointer_target`:
//! the panels, pop-ups and menus in front, only the lock screen while the session is locked). Who hears it depends on the program:
//!
//! - **A program that took tablet-v2** (bound the manager and asked for the seat's tablet seat, as GTK, Qt, Krita and XWayland
//!   do) hears the pen itself while the pen is over it: proximity in and out, the tip down and up, motion, pressure, tilt,
//!   distance (and rotation, the slider and the wheel where the tool has them), the side buttons, the tool's type (the eraser end
//!   is a tool of its own) and a frame after each change. Nothing of it reaches the program as the pointer. The pointer looks as
//!   the program sets it for the tool (zwp_tablet_tool_v2.set_cursor, or cursor-shape-v1), the default arrow until it does.
//! - **Any other program**, and the compositor's own parts (title bars, grips, the background), get the pen as the pointer: its
//!   tip is the left button, its first side button the right one and its second the middle one (`pen_button`).
//!
//! XWayland takes tablet-v2, so X11 programs hear the pen from the X server, as a stylus with pressure and, for those that know
//! no pens, as the pointer: the tip is button 1, the side buttons are 2 and 3, as X11's own tablet driver has them.
//!
//! The pen goes through the pointer's doors: it is input (idle), waits with the rest for the X server (state/waiting.rs) and
//! follows what comes, goes or moves under it while it rests (`App::renew_pointer`). Its tip is the finger's as well: it gives
//! the keyboard to what it touches, and on a screen that is off it is a tap (touch.rs), which no program hears.
//!
//! Which of the two a program hears is settled while nothing of the pen is held: once the tip or a side button is down,
//! everything goes where that press went until it is let go. The pen stays the pointer while the window switcher is open, while
//! a mouse's button or drag holds the pointer, and while Super is held (Super+drag moves and resizes windows, as with the
//! mouse). A window's own move or resize and a program's drag begun with the tip go on until it lifts, and end when the pen is
//! taken away (grabs.rs). A mouse that moves or clicks takes the pointer back until the pen moves again.
//!
//! The devices come from libinput (udev.rs, through `on_touch`): a tablet is offered to the programs when it appears and taken
//! back when it goes, a tool when it first comes near. The headless backend gives a pen of its own the same way, from its control
//! socket (headless/pen.rs: `pen-in`, `pen-move`, `pen-down`, `pen-up`, `pen-button`, `pen-out`, `pen-unplug`), for the tests.

use smithay::backend::input::{
    AbsolutePositionEvent, ButtonState, Device, DeviceCapability, Event, InputBackend, InputEvent, InputTime, ProximityState,
    TabletToolButtonEvent, TabletToolDescriptor, TabletToolEvent, TabletToolProximityEvent, TabletToolTipEvent, TabletToolTipState,
};
use smithay::input::pointer::{CursorIcon, CursorImageStatus};
use smithay::input::tablet::tool::{
    AxisFrame, ButtonEvent, DownEvent, DownGrab, MotionEvent, ProximityInEvent, ProximityOutEvent, TabletToolHandle, UpEvent,
};
use smithay::input::tablet::{TabletDescriptor, TabletSeatTrait};
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{IsAlive, Logical, Point, Serial, Size, SERIAL_COUNTER};

use crate::state::{App, PtrFocus};

/// What is under the pen, and where its origin is on screen.
type Under = Option<(PtrFocus, Point<f64, Logical>)>;

/// The pen's buttons as pointer buttons: BTN_STYLUS (0x14b) the right one, BTN_STYLUS2 (0x14c) the middle one.
pub fn pen_button(code: u32) -> u32 {
    match code {
        0x14b => 0x111,
        0x14c => 0x112,
        c => c,
    }
}

/// What the pen is doing now. One tool at a time: a pen's eraser end is another one, and so is the pen of a second tablet.
#[derive(Default)]
pub struct Pen {
    /// The tool near the glass.
    pub tool: Option<TabletToolHandle<App>>,
    /// Where it is, in the space of all screens.
    pub at: Point<f64, Logical>,
    /// It moved the pointer last, and not the mouse.
    leads: bool,
    /// The program hears the pen itself (tablet-v2), and not the pointer.
    tablet: bool,
    /// The tip is down, and the side buttons that are; what the first of them went down on.
    tip: bool,
    buttons: Vec<u32>,
    pressed: Under,
    /// The tip went down for nobody (on a dark screen, or before the session was locked): its lift is nobody's either.
    unheard: bool,
}

impl Pen {
    /// The tip or a side button is down: where the pen goes stays as it is until all are let go.
    fn held(&self) -> bool {
        self.tip || !self.buttons.is_empty()
    }

    /// The mouse has the pointer now, until the pen moves again.
    pub fn gives_way(&mut self) {
        self.leads = false;
    }

    /// The pointer went to `pos`, and nobody is told yet (`App::motion`): when the pen moved it, that is where the pen is.
    pub fn held_back(&mut self, pos: Point<f64, Logical>) {
        if self.leads {
            self.at = pos;
        }
    }

    /// The pointer is where the pen is, and the program under it hears the pen itself.
    pub fn is_pen(&self) -> bool {
        self.leads && self.tablet
    }

    /// The same, with the tip or a side button down.
    pub fn holds(&self) -> bool {
        self.is_pen() && self.held()
    }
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

/// The tool's tip drags something, or moves or resizes a window: more than a press it holds.
fn in_a_drag(tool: &TabletToolHandle<App>) -> bool {
    tool.with_grab(|_, g| g.downcast_ref::<DownGrab<App>>().is_none()) == Some(true)
}

impl App {
    /// The pen's events from a device (libinput, through `on_touch`, or the headless pen; `at` finds libinput's point across the
    /// glass in the space of all screens): true when the event was the pen's. A tablet appearing or going is noted, and false: the
    /// device list takes it too.
    pub fn on_pen<B: InputBackend>(&mut self, event: &InputEvent<B>, at: &dyn Fn(Point<f64, Logical>) -> Point<f64, Logical>) -> bool {
        // libinput gives a point scaled to a size: 1 by 1 gives it from 0 to 1, as the glass is built
        let glass: Size<i32, Logical> = (1, 1).into();
        match event {
            InputEvent::DeviceAdded { device } if device.has_capability(DeviceCapability::TabletTool) => {
                self.tablet_added(TabletDescriptor::from(device));
                return false;
            }
            InputEvent::DeviceRemoved { device } if device.has_capability(DeviceCapability::TabletTool) => {
                self.tablet_removed(TabletDescriptor::from(device));
                return false;
            }
            InputEvent::TabletToolAxis { event } => {
                self.pen_motion(event.tool(), at(event.position_transformed(glass)), axes(event), event.time())
            }
            InputEvent::TabletToolProximity { event } if event.state() == ProximityState::Out => self.pen_out(event.tool(), event.time()),
            InputEvent::TabletToolProximity { event } => self.pen_in(
                TabletDescriptor::from(&event.device()),
                event.tool(),
                at(event.position_transformed(glass)),
                axes(event),
                event.time(),
            ),
            InputEvent::TabletToolTip { event } => self.pen_tip(
                event.tool(),
                at(event.position_transformed(glass)),
                axes(event),
                event.tip_state() == TabletToolTipState::Down,
                event.time(),
            ),
            InputEvent::TabletToolButton { event } => {
                self.pen_side_button(event.tool(), event.button(), event.button_state(), event.time())
            }
            _ => return false,
        }
        true
    }

    /// A tablet appeared: the programs that took tablet-v2 are told of it.
    pub fn tablet_added(&mut self, tablet: TabletDescriptor) {
        if self.waits(None) {
            return self.later(move |app| app.tablet_added(tablet));
        }
        self.seat.tablet_seat().add_wp_tablet(&self.display_handle, &tablet);
    }

    /// A tablet went: a tool still near it goes away, the programs are told, and with the last one its tools go too.
    pub fn tablet_removed(&mut self, tablet: TabletDescriptor) {
        if self.waits(None) {
            return self.later(move |app| app.tablet_removed(tablet));
        }
        let near = self.pen.tool.as_ref().and_then(|t| t.current_tablet());
        if near.is_some_and(|t| *t.descriptor() == tablet) {
            self.pen_gone(InputTime::now());
        }
        let seat = self.seat.tablet_seat();
        seat.remove_tablet(&tablet);
        if seat.count_tablets() == 0 {
            seat.clear_tools();
        }
    }

    /// The tool near the glass, when it is this one.
    fn pen_near(&self, tool: &TabletToolDescriptor) -> Option<TabletToolHandle<App>> {
        self.pen.tool.clone().filter(|t| t.descriptor() == tool)
    }

    /// The tool `desc` came near the glass of `tablet`, at `pos` (in the space of all screens).
    pub fn pen_in(
        &mut self,
        tablet: TabletDescriptor,
        desc: TabletToolDescriptor,
        pos: Point<f64, Logical>,
        axes: AxisFrame,
        time: InputTime,
    ) {
        if self.waits(None) {
            return self.later(move |app| app.pen_in(tablet, desc, pos, axes, time));
        }
        // (one that is still near leaves: Smithay waits for ever for a tool told twice that it came near)
        self.pen_gone(time);
        let (seat, dh) = (self.seat.tablet_seat(), self.display_handle.clone());
        let tablet = seat.get_tablet(&tablet).unwrap_or_else(|| seat.add_wp_tablet(&dh, &tablet));
        let tool = seat.get_tool(&desc).unwrap_or_else(|| seat.add_wp_tool(self, &dh, &desc));
        // near, and over what `pen_to` finds
        let event = ProximityInEvent { location: pos, axis: None, serial: SERIAL_COUNTER.next_serial(), time };
        tool.proximity_in(self, None, tablet, &event);
        self.pen = Pen { tool: Some(tool.clone()), ..Pen::default() };
        self.pen_to(&tool, pos, axes, time);
        tool.frame(self, time);
    }

    /// The tool went away from the glass.
    pub fn pen_out(&mut self, desc: TabletToolDescriptor, time: InputTime) {
        if self.waits(None) {
            return self.later(move |app| app.pen_out(desc, time));
        }
        if self.pen_near(&desc).is_some() {
            self.input_seen();
            self.pen_gone(time);
        }
    }

    /// The tool near the glass, if there is one, is no longer: what it held ends (a drag, without a drop; a window it moves stays
    /// where it is), its program is told, and the pointer is the pointer again.
    fn pen_gone(&mut self, time: InputTime) {
        let pen = std::mem::take(&mut self.pen);
        let Some(tool) = &pen.tool else { return };
        tool.proximity_out(self, &ProximityOutEvent { serial: SERIAL_COUNTER.next_serial(), time });
        tool.frame(self, time);
        if !pen.tablet {
            // what it held it held as the pointer, whose buttons do not stay down behind it
            for b in pen.tip.then_some(0x110).into_iter().chain(pen.buttons.iter().map(|b| pen_button(*b))) {
                self.button(b, ButtonState::Released, time);
            }
        } else if pen.leads {
            // the arrow, until the pointer comes into a program that sets its own (`renew_pointer`)
            self.pen_look(CursorImageStatus::Named(CursorIcon::Default));
        }
    }

    /// The pen moved the pointer to `pos`, as a mouse does, and its `axes` changed. (The program's frame is the caller's.)
    fn pen_to(&mut self, tool: &TabletToolHandle<App>, pos: Point<f64, Logical>, axes: AxisFrame, time: InputTime) {
        // (over a window that moved under it, it moved too: as the tip lifts, Smithay tells the program once more where in it the
        // pen last was)
        if self.pen.leads && self.pen.at == pos && self.target_under(pos) == self.pointed {
            // pressed harder, or the tip of a pen at rest: what is there may have changed, as for a mouse's button
            self.input_seen();
            self.renew_pointer(true);
        } else {
            self.pen.leads = true;
            self.pointer_goes(pos, time);
        }
        // (nobody hears them while it is the pointer)
        tool.axis(self, axes);
    }

    /// The pointer goes to `pos`, over `under` (`App::motion`): the tool is told, when the pen brings it there, and leaves the
    /// program it is over when the mouse does. True when that program hears the pen itself: the pointer is then in none.
    pub fn pen_follows(&mut self, under: &Under, pos: Point<f64, Logical>, serial: Serial, time: InputTime) -> bool {
        let Some(tool) = self.pen.tool.clone() else { return false };
        let had = tool.current_focus();
        if !self.pen.leads {
            // (what it holds it goes on holding)
            if had.is_some() && !self.pen.held() {
                tool.motion(self, None, &MotionEvent { location: self.pen.at, serial, time });
                tool.frame(self, time);
                self.pen_look(CursorImageStatus::Named(CursorIcon::Default));
            }
            return false;
        }
        self.pen.at = pos;
        if !self.pen.held() {
            self.pen.tablet = self.takes_pen(&tool, under.as_ref());
        }
        // What got the press has the pen until all is let go. A drag goes by what is under it, though not once its program is gone:
        // the next one would hear a tip come down that never did there.
        let drags = in_a_drag(&tool);
        let focus = match self.pen.pressed.clone().filter(|p| p.0.alive()) {
            _ if !self.pen.tablet => None,
            _ if !self.pen.held() => under.clone(),
            None => None,
            Some(_) if drags => under.clone(),
            Some(p) => Some(under.clone().filter(|u| u.0 == p.0).unwrap_or(p)),
        };
        tool.motion(self, focus, &MotionEvent { location: pos, serial, time });
        // (the look a program gave it is for that program only)
        if tool.current_focus() != had {
            self.pen_look(CursorImageStatus::Named(CursorIcon::Default));
        }
        self.pen.tablet
    }

    /// What hears the pen at `pos`: what the first of its tip and side buttons went down on (wherever it is by now), else what is
    /// under it, there.
    fn hears_pen(&self, pos: Point<f64, Logical>) -> Option<(PtrFocus, Option<Point<f64, Logical>>)> {
        let pressed = self.pen.pressed.as_ref().filter(|_| self.pen.held());
        pressed.map(|(f, _)| (f.clone(), None)).or_else(|| self.target_under(pos).map(|(f, _)| (f, Some(pos))))
    }

    /// Does the program of this surface take the tool as a pen now? Not while the window switcher is open, a mouse's button or a
    /// drag holds the pointer, or Super is held (Super+drag).
    fn takes_pen(&self, tool: &TabletToolHandle<App>, on: Option<&(PtrFocus, Point<f64, Logical>)>) -> bool {
        if self.switcher.is_some() || self.pointer.is_grabbed() || self.keyboard.modifier_state().logo {
            return false;
        }
        let client = on.and_then(|(f, _)| self.display_handle.get_client(f.surface().id()).ok());
        client.is_some_and(|c| tool.client_tools(&c).next().is_some())
    }

    /// A pen at rest is no longer heard as it should be: Super was let go, the switcher closed, the mouse's drag ended, or its
    /// program took tablet-v2 only now. (What it holds it goes on holding.)
    pub fn pen_turns(&self) -> bool {
        let Some(tool) = self.pen.tool.as_ref().filter(|_| self.pen.leads && !self.pen.held()) else { return false };
        self.takes_pen(tool, self.pointed.as_ref()) != self.pen.tablet
    }

    /// The tool moved to `pos` and/or its axes changed, over the glass.
    pub fn pen_motion(&mut self, desc: TabletToolDescriptor, pos: Point<f64, Logical>, axes: AxisFrame, time: InputTime) {
        if self.waits(None) {
            return self.later(move |app| app.pen_motion(desc, pos, axes, time));
        }
        let Some(tool) = self.pen_near(&desc) else { return };
        self.pen_to(&tool, pos, axes, time);
        tool.frame(self, time);
    }

    /// The tip touched the glass (`down`) or lifted, at `pos`.
    pub fn pen_tip(&mut self, desc: TabletToolDescriptor, pos: Point<f64, Logical>, axes: AxisFrame, down: bool, time: InputTime) {
        self.wake();
        if down && !self.power.is_on(&self.touch_output()) {
            self.pen.unheard = true;
            return self.tap_on_dark_screen(std::time::Instant::now());
        }
        let on = down.then(|| self.hears_pen(pos)).flatten();
        if self.waits(on) {
            let made_on = self.waits_for();
            return self.later(move |app| match made_on {
                Some(x) if !app.hears_pen(pos).is_some_and(|(on, _)| on.is_x11(&x)) => app.pen.unheard = true,
                _ => app.pen_tip(desc, pos, axes, down, time),
            });
        }
        let Some(tool) = self.pen_near(&desc) else { return };
        self.pen_to(&tool, pos, axes, time);
        if std::mem::take(&mut self.pen.unheard) && !down {
            return tool.frame(self, time);
        }
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            let (how, who) = (if down { "down" } else { "up" }, if self.pen.tablet { "the pen" } else { "the pointer" });
            eprintln!("pen {how} at {:.0},{:.0}, as {who}", pos.x, pos.y);
        }
        let serial = SERIAL_COUNTER.next_serial();
        if down {
            self.pen_pressed(serial);
        }
        self.pen.tip = down;
        if !self.pen.tablet {
            tool.frame(self, time);
            return self.button(0x110, if down { ButtonState::Pressed } else { ButtonState::Released }, time);
        }
        if down {
            tool.down(self, &DownEvent { serial, time });
        } else {
            if in_a_drag(&tool) {
                // a side button still down is let go with the tip: it went down elsewhere, and what is under the drag as it ends
                // would hear it come down there
                for button in std::mem::take(&mut self.pen.buttons) {
                    tool.button(self, &ButtonEvent { serial, button, state: ButtonState::Released, time });
                }
            }
            tool.up(self, &UpEvent { serial, time });
        }
        tool.frame(self, time);
    }

    /// A side button of the tool (a kernel code: BTN_STYLUS, BTN_STYLUS2) went down or up.
    pub fn pen_side_button(&mut self, desc: TabletToolDescriptor, button: u32, state: ButtonState, time: InputTime) {
        let (down, pos) = (state == ButtonState::Pressed, self.pen.at);
        let on = down.then(|| self.hears_pen(pos)).flatten();
        if self.waits(on) {
            let made_on = self.waits_for();
            return self.later(move |app| {
                if made_on.is_none_or(|x| app.hears_pen(pos).is_some_and(|(on, _)| on.is_x11(&x))) {
                    app.pen_side_button(desc, button, state, time);
                }
            });
        }
        let Some(tool) = self.pen_near(&desc) else { return };
        let serial = SERIAL_COUNTER.next_serial();
        if down {
            self.pen_to(&tool, pos, AxisFrame::default(), time);
            self.pen_pressed(serial);
            self.pen.buttons.push(button);
        } else {
            // the release of a press that nobody heard
            let Some(i) = self.pen.buttons.iter().position(|b| *b == button) else { return };
            self.pen.buttons.remove(i);
        }
        if !self.pen.tablet {
            tool.frame(self, time);
            return self.button(pen_button(button), state, time);
        }
        self.input_seen();
        tool.button(self, &ButtonEvent { serial, button, state, time });
        tool.frame(self, time);
    }

    /// The tip or a side button goes down. The first of them gives the keyboard and the front to what it is on, as a click does
    /// (`App::button` does it for the pointer).
    fn pen_pressed(&mut self, serial: Serial) {
        // Ctrl held for it is not a tap of Ctrl
        self.tap = None;
        if self.pen.held() {
            return;
        }
        if self.pointed.is_none() {
            // (the press waited in vain, and its movement to here is still held back: `motion`)
            self.renew_pointer(true);
        }
        self.pen.pressed.clone_from(&self.pointed);
        if self.pen.tablet {
            self.menus_see_press(self.pen.at);
            self.focus_at(self.pen.at, serial);
        }
    }

    /// The pointer's look while the pen is over a tablet-v2 program (a program's own for the tool, or the arrow), not over a
    /// drag's closed hand.
    pub fn pen_look(&mut self, image: CursorImageStatus) {
        if !self.drags() {
            self.show_cursor(image);
        }
    }

    /// What the pen holds in a program ends here (the session was locked or unlocked, `let_go_of_input`): the program is told the
    /// tip lifted and the pen left, a drag is cancelled, a window it moves stays where it is. Its tip is nobody's until it lifts.
    /// (What it holds as the pointer ends with the pointer's.)
    pub fn pen_lets_go(&mut self) {
        let Some(tool) = self.pen.tool.clone().filter(|_| self.pen.tablet) else { return };
        let (serial, time) = (SERIAL_COUNTER.next_serial(), InputTime::now());
        // off everything first: a grab that ends gives the tool back to what it was last told is under it
        tool.motion(self, None, &MotionEvent { location: self.pen.at, serial, time });
        if tool.is_grabbed() {
            tool.unset_grab(self, serial, time);
        }
        // nor does Smithay count them as down: the lock screen would hear them come down as the pen comes over it
        if std::mem::take(&mut self.pen.tip) {
            self.pen.unheard = true;
            tool.up(self, &UpEvent { serial, time });
        }
        for button in std::mem::take(&mut self.pen.buttons) {
            tool.button(self, &ButtonEvent { serial, button, state: ButtonState::Released, time });
        }
        tool.frame(self, time);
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
