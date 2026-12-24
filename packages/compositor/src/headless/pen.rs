//! The headless backend's pen, on a tablet of its own: `pen-in X Y [pen|eraser]` (X, Y in the touchscreen's screen, as a finger's),
//! `pen-move X Y [PRESSURE [TILT_X TILT_Y]]`, `pen-down [PRESSURE]` and `pen-up` (the tip where the pen is),
//! `pen-button 1|2 press|release` (BTN_STYLUS, BTN_STYLUS2), `pen-out` and `pen-unplug`, each a frame of its own; the tool is a pen
//! with pressure, tilt and distance, the eraser its other end (a tool of its own, as libinput tells it).
//!
//! Each command is given to the compositor as an event of a device, as libinput gives one, so the tests go through what reads
//! those too (`App::on_pen`).

use smithay::backend::input::{
    AbsolutePositionEvent, ButtonState, Device, DeviceCapability, Event, InputBackend, InputEvent, InputTime, ProximityState,
    TabletToolAxisEvent, TabletToolButtonEvent, TabletToolCapabilities, TabletToolDescriptor, TabletToolEvent, TabletToolProximityEvent,
    TabletToolTipEvent, TabletToolTipState, TabletToolType, UnusedEvent,
};
use smithay::input::tablet::tool::AxisFrame;
use smithay::utils::{Logical, Point};

use super::{number, on_touchscreen, Headless};
use crate::state::App;

/// A pen command, done; None: not one.
pub fn command(words: &[&str], app: &mut App, h: &mut Headless) -> Option<Result<Vec<String>, String>> {
    if !words.first().is_some_and(|w| w.starts_with("pen-")) {
        return None;
    }
    let usage = "pen-in X Y [pen|eraser], pen-move X Y [PRESSURE [TILT_X TILT_Y]], pen-down [PRESSURE], pen-up, \
                 pen-button 1|2 press|release, pen-out, pen-unplug";
    Some(does(words, app, h).ok_or_else(|| usage.to_string()).and_then(|r| r.map(|()| vec![])))
}

/// None: not understood.
fn does(words: &[&str], app: &mut App, h: &mut Headless) -> Option<Result<(), String>> {
    let pressed = |v: &str| Some(AxisFrame::default().pressure(number(v)?.clamp(0.0, 1.0)));
    let mut pen = match words {
        ["pen-in", x, y, kind @ ..] => {
            let tool_type = match kind {
                [] | ["pen"] => TabletToolType::Pen,
                ["eraser"] => TabletToolType::Eraser,
                _ => return None,
            };
            let capabilities = TabletToolCapabilities::PRESSURE | TabletToolCapabilities::TILT | TabletToolCapabilities::DISTANCE;
            let tool = TabletToolDescriptor { tool_type, hardware_serial: 1, hardware_id_wacom: 0, capabilities };
            Pen { tool, at: on_touchscreen(app, x, y)?, axes: AxisFrame::default().distance(0.1), on: true, button: 0 }
        }
        _ => match h.pen.clone() {
            Some((tool, at)) => Pen { tool, at, axes: AxisFrame::default(), on: false, button: 0 },
            None => return Some(Err("no pen near: pen-in first".into())),
        },
    };
    let mut near = true;
    let event = match words {
        ["pen-in", ..] => InputEvent::TabletToolProximity { event: pen.clone() },
        ["pen-move", x, y, axes @ ..] => {
            pen.at = on_touchscreen(app, x, y)?;
            pen.axes = match axes {
                [] => AxisFrame::default(),
                [pressure] => pressed(pressure)?,
                [pressure, tx, ty] => pressed(pressure)?.tilt(number(tx)?, number(ty)?),
                _ => return None,
            };
            InputEvent::TabletToolAxis { event: pen.clone() }
        }
        ["pen-down", pressure @ ..] => {
            pen.axes = match pressure {
                [] => AxisFrame::default(),
                [pressure] => pressed(pressure)?,
                _ => return None,
            };
            pen.on = true;
            InputEvent::TabletToolTip { event: pen.clone() }
        }
        ["pen-up"] => InputEvent::TabletToolTip { event: pen.clone() },
        ["pen-button", n @ ("1" | "2"), st @ ("press" | "release")] => {
            (pen.button, pen.on) = (if *n == "1" { 0x14b } else { 0x14c }, *st == "press");
            InputEvent::TabletToolButton { event: pen.clone() }
        }
        ["pen-out"] => {
            near = false;
            InputEvent::TabletToolProximity { event: pen.clone() }
        }
        ["pen-unplug"] => {
            near = false;
            InputEvent::DeviceRemoved { device: Tablet }
        }
        _ => return None,
    };
    h.pen = near.then_some((pen.tool, pen.at));
    // (the point is in the space of all screens already)
    app.on_pen::<PenInput>(&event, &|at| at);
    Some(Ok(()))
}

/// The pen as an input device's events.
#[derive(Debug)]
struct PenInput;

#[derive(Debug, PartialEq, Eq, Hash)]
struct Tablet;

/// What the pen did, and where and how it is.
#[derive(Debug, Clone)]
struct Pen {
    tool: TabletToolDescriptor,
    at: Point<f64, Logical>,
    axes: AxisFrame,
    /// The pen came near, its tip touched the glass, or `button` went down (and not the opposite).
    on: bool,
    button: u32,
}

impl Device for Tablet {
    fn id(&self) -> String {
        self.name()
    }
    fn name(&self) -> String {
        "yggdrasil-headless-pen".into()
    }
    fn has_capability(&self, capability: DeviceCapability) -> bool {
        capability == DeviceCapability::TabletTool
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        None
    }
}

impl Event<PenInput> for Pen {
    fn time(&self) -> InputTime {
        InputTime::now()
    }
    fn device(&self) -> Tablet {
        Tablet
    }
}

impl AbsolutePositionEvent<PenInput> for Pen {
    fn x(&self) -> f64 {
        self.at.x
    }
    fn y(&self) -> f64 {
        self.at.y
    }
    fn x_transformed(&self, _: i32) -> f64 {
        self.at.x
    }
    fn y_transformed(&self, _: i32) -> f64 {
        self.at.y
    }
}

impl TabletToolEvent<PenInput> for Pen {
    fn tool(&self) -> TabletToolDescriptor {
        self.tool.clone()
    }
    fn delta_x(&self) -> f64 {
        0.0
    }
    fn delta_y(&self) -> f64 {
        0.0
    }
    fn distance(&self) -> f64 {
        self.axes.distance.unwrap_or_default()
    }
    fn distance_has_changed(&self) -> bool {
        self.axes.distance.is_some()
    }
    fn pressure(&self) -> f64 {
        self.axes.pressure.unwrap_or_default()
    }
    fn pressure_has_changed(&self) -> bool {
        self.axes.pressure.is_some()
    }
    fn slider_position(&self) -> f64 {
        0.0
    }
    fn slider_has_changed(&self) -> bool {
        false
    }
    fn tilt_x(&self) -> f64 {
        self.axes.tilt.unwrap_or_default().0
    }
    fn tilt_x_has_changed(&self) -> bool {
        self.axes.tilt.is_some()
    }
    fn tilt_y(&self) -> f64 {
        self.axes.tilt.unwrap_or_default().1
    }
    fn tilt_y_has_changed(&self) -> bool {
        self.axes.tilt.is_some()
    }
    fn rotation(&self) -> f64 {
        0.0
    }
    fn rotation_has_changed(&self) -> bool {
        false
    }
    fn wheel_delta(&self) -> f64 {
        0.0
    }
    fn wheel_delta_discrete(&self) -> i32 {
        0
    }
    fn wheel_has_changed(&self) -> bool {
        false
    }
}

impl TabletToolAxisEvent<PenInput> for Pen {}

impl TabletToolProximityEvent<PenInput> for Pen {
    fn state(&self) -> ProximityState {
        if self.on {
            ProximityState::In
        } else {
            ProximityState::Out
        }
    }
}

impl TabletToolTipEvent<PenInput> for Pen {
    fn tip_state(&self) -> TabletToolTipState {
        if self.on {
            TabletToolTipState::Down
        } else {
            TabletToolTipState::Up
        }
    }
}

impl TabletToolButtonEvent<PenInput> for Pen {
    fn button(&self) -> u32 {
        self.button
    }
    fn seat_button_count(&self) -> u32 {
        self.on.into()
    }
    fn button_state(&self) -> ButtonState {
        if self.on {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        }
    }
}

impl InputBackend for PenInput {
    type Device = Tablet;
    type KeyboardKeyEvent = UnusedEvent;
    type PointerAxisEvent = UnusedEvent;
    type PointerButtonEvent = UnusedEvent;
    type PointerMotionEvent = UnusedEvent;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = Pen;
    type TabletToolProximityEvent = Pen;
    type TabletToolTipEvent = Pen;
    type TabletToolButtonEvent = Pen;
    type TabletPadButtonEvent = UnusedEvent;
    type TabletPadRingEvent = UnusedEvent;
    type TabletPadStripEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}
