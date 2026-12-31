//! The compositor's grabs of the pointer and the touchscreen: a window moved or resized (the xdg `move` and `resize` requests,
//! sent when an app's own title bar or edge is dragged; X11's `_NET_WM_MOVERESIZE`; Super+drag, the grips and the title area),
//! and a program's drag and drop (`DragGrab`).
//!
//! A move or a resize (`Move`, `Resize`: what the window does) is held by a pointer button (`ByButton`) until that button is let
//! go, by a finger (`ByFinger`) until that finger lifts or the touchscreen cancels it, or by the pen's tip on a program that
//! hears the pen itself (`ByPen`, pen.rs) until it lifts or the pen is taken away. A drag is held in the same three ways.

use smithay::backend::input::InputTime;
use smithay::desktop::Window;
use smithay::input::dnd::GrabType;
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
    GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData as PointerStart,
    MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
};
use smithay::input::tablet::tool::{self as pen, GrabStartData as PenStart, TabletToolGrab, TabletToolInnerHandle};
use smithay::input::touch::{self, GrabStartData as TouchStart, TouchGrab, TouchInnerHandle};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::utils::{Logical, Point, Size};

use crate::state::{App, PtrFocus};

/// The window may not be made smaller than this.
const MIN_W: i32 = 240;
const MIN_H: i32 = 140;

/// How far the pointer or finger goes, in pixels, before a window that is laid out (maximized, snapped, a tile) is taken out of
/// its place by a move or a resize: a click, a double click or a shaky hand leaves it. GTK's own drag distance.
const DRAG_OUT: f64 = 8.0;
/// A window held this near its top is held by its title bar, which is as high whatever the window's size.
const TITLE_BAR: f64 = 60.0;

/// What is under the pointer, a finger or the pen: the surface and where its origin is.
type Under = Option<(PtrFocus, Point<f64, Logical>)>;

/// What the window does while the button or finger holding it is `moved` from where it went down.
pub trait Follow: Send + 'static {
    fn follow(&mut self, data: &mut App, moved: Point<f64, Logical>);

    /// The button holding it was let go.
    fn let_go(&mut self, _data: &mut App) {}
}

/// One of the compositor's window buttons (deco.rs), held down: `App::bar_pressed` says which.
pub struct PressedButton;

impl Follow for PressedButton {
    fn follow(&mut self, _data: &mut App, _moved: Point<f64, Logical>) {}

    fn let_go(&mut self, data: &mut App) {
        // once the pointer has done with this event: what the button does may move the pointer to another window
        if let Some((surface, hit)) = data.bar_pressed.take() {
            data.loop_handle.insert_idle(move |app| app.bar_released(&surface, hit));
        }
    }
}

/// The window moves as far as the pointer or finger has. One that is laid out leaves its place first (`App::drag_out`: a
/// maximized or snapped window has its earlier size again), once the drag has gone `DRAG_OUT`, and goes on in the same drag,
/// held where it was pressed: at the same share of its width, and as far below its top.
pub struct Move {
    window: Window,
    origin: Point<i32, Logical>,
    /// where the button or finger went down
    pressed: Point<f64, Logical>,
    /// a window that left its place: where it is held
    held: Option<Held>,
}

/// Where a window is held: the share of its width, and from its top (pixels on its title bar, a share of its height below).
struct Held {
    along: f64,
    down: Down,
}

enum Down {
    Pixels(f64),
    Share(f64),
}

impl Held {
    fn new(at: Point<f64, Logical>, size: Size<i32, Logical>) -> Held {
        let share = |v: f64, of: i32| (v / f64::from(of.max(1))).clamp(0.0, 1.0);
        let down = if at.y < TITLE_BAR { Down::Pixels(at.y) } else { Down::Share(share(at.y, size.h)) };
        Held { along: share(at.x, size.w), down }
    }

    /// The point held, from the corner of the window at `size`.
    fn at(&self, size: Size<i32, Logical>) -> Point<f64, Logical> {
        let y = match self.down {
            Down::Pixels(y) => y,
            Down::Share(s) => s * f64::from(size.h),
        };
        (self.along * f64::from(size.w), y).into()
    }
}

impl Move {
    /// `window` (at `origin`) moved by a button or finger that went down at `pressed`.
    pub fn new(window: Window, origin: Point<i32, Logical>, pressed: Point<f64, Logical>) -> Move {
        Move { window, origin, pressed, held: None }
    }
}

impl Follow for Move {
    fn follow(&mut self, data: &mut App, moved: Point<f64, Logical>) {
        // it went full screen meanwhile: it stays so
        if crate::state::full_screen_ahead(&self.window) {
            return;
        }
        if data.laid_out(&self.window) {
            if moved.x.hypot(moved.y) < DRAG_OUT {
                return;
            }
            self.held = Some(Held::new(self.pressed - self.origin.to_f64(), crate::state::window_size(&self.window)));
            data.drag_out(&self.window);
        }
        // a window is being moved: the control socket's watchers hear "move" (the panel looks for a drag to the notch only now,
        // YGG-145); the grab's end says "moved"
        data.moving = true;
        data.by_hand = Some(self.window.clone());
        let to = match &self.held {
            None => self.origin.to_f64() + moved,
            // from its size as it will be: a program that picks its own (it had no earlier one) is held right once it has
            Some(h) => self.pressed + moved - h.at(crate::state::size_to_be(&self.window)),
        }
        .to_i32_round();
        data.space.map_element(self.window.clone(), to, true);
        crate::state::x11_place(&self.window, to, crate::state::window_size(&self.window));
    }
}

/// The window's edge (or the two at a corner) moves as far as the pointer or finger has. Taken anywhere in the window
/// (Super+right-drag, `anywhere`), one that is laid out leaves its place first, once the drag has gone `DRAG_OUT` (as for `Move`),
/// and is resized from the place and size it had before (YGG-501). Taken by an edge, it is resized where it is: the edge stays
/// under the pointer.
pub struct Resize {
    window: Window,
    pub edges: ResizeEdge,
    origin: Point<i32, Logical>,
    size: Size<i32, Logical>,
    anywhere: bool,
    /// How far the drag had gone when `origin` and `size` were read: nothing, but for a window laid out in the middle of it.
    from: Point<f64, Logical>,
    begun: bool,
}

impl Resize {
    /// `window` (at `origin`, of `size`) resized by its `edges`.
    pub fn new(window: Window, edges: ResizeEdge, origin: Point<i32, Logical>, size: Size<i32, Logical>) -> Resize {
        Resize { window, edges, origin, size, anywhere: false, from: (0.0, 0.0).into(), begun: false }
    }

    /// The same, taken anywhere in the window and not by an edge of it.
    pub fn anywhere(self) -> Resize {
        Resize { anywhere: true, ..self }
    }

    fn has(&self, names: &[ResizeEdge]) -> bool {
        names.contains(&self.edges)
    }
}

impl Follow for Resize {
    fn follow(&mut self, data: &mut App, moved: Point<f64, Logical>) {
        // it went full screen meanwhile: it stays so
        if crate::state::full_screen_ahead(&self.window) {
            return;
        }
        if self.anywhere && data.laid_out(&self.window) {
            if moved.x.hypot(moved.y) < DRAG_OUT {
                return;
            }
            data.drag_out(&self.window);
            self.origin = data.space.element_location(&self.window).unwrap_or(self.origin);
            self.size = crate::state::size_to_be(&self.window);
            if self.begun {
                // laid out in the middle of the drag (Super+Up): what was dragged before is in its size already
                self.from = moved;
            }
        }
        self.begun = true;
        let moved = moved - self.from;
        data.by_hand = Some(self.window.clone());
        let (dx, dy) = (moved.x as i32, moved.y as i32);
        let left = self.has(&[ResizeEdge::Left, ResizeEdge::TopLeft, ResizeEdge::BottomLeft]);
        let right = self.has(&[ResizeEdge::Right, ResizeEdge::TopRight, ResizeEdge::BottomRight]);
        let top = self.has(&[ResizeEdge::Top, ResizeEdge::TopLeft, ResizeEdge::TopRight]);
        let bottom = self.has(&[ResizeEdge::Bottom, ResizeEdge::BottomLeft, ResizeEdge::BottomRight]);
        let mut w = self.size.w
            + if right {
                dx
            } else if left {
                -dx
            } else {
                0
            };
        let mut h = self.size.h
            + if bottom {
                dy
            } else if top {
                -dy
            } else {
                0
            };
        w = w.max(MIN_W);
        h = h.max(MIN_H);
        if let Some(t) = self.window.toplevel() {
            t.with_pending_state(|s| s.size = Some(crate::state::sent_size(&self.window, (w, h).into())));
            t.send_pending_configure();
        }
        // dragging the left or top edge also moves the window's corner, so the opposite edge stays where it was
        let x = if left { self.origin.x + self.size.w - w } else { self.origin.x };
        let y = if top { self.origin.y + self.size.h - h } else { self.origin.y };
        data.space.map_element(self.window.clone(), (x, y), false);
        // an X11 window is given its new size and place at once (it has no configure round trip like a Wayland one)
        crate::state::x11_place(&self.window, (x, y).into(), (w, h).into());
    }
}

/// A move or resize held by a pointer button, until it is let go. The pointer's motion reaches no program meanwhile: the window
/// being dragged is not "hovered" during the drag.
pub struct ByButton<F> {
    pub start: PointerStart<App>,
    pub what: F,
}

impl<F: Follow> PointerGrab<App> for ByButton<F> {
    fn motion(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, _focus: Under, event: &MotionEvent) {
        handle.motion(data, None, event);
        self.what.follow(data, event.location - self.start.location);
    }

    fn relative_motion(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, focus: Under, event: &RelativeMotionEvent) {
        handle.relative_motion(data, focus, event);
    }

    fn button(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &ButtonEvent) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&self.start.button) {
            self.what.let_go(data);
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, details: AxisFrame) {
        handle.axis(data, details);
    }

    fn frame(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeBeginEvent) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeUpdateEvent) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeEndEvent) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchBeginEvent) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchUpdateEvent) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchEndEvent) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GestureHoldBeginEvent) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(&mut self, data: &mut App, handle: &mut PointerInnerHandle<'_, App>, event: &GestureHoldEndEvent) {
        handle.gesture_hold_end(data, event);
    }

    fn start_data(&self) -> &PointerStart<App> {
        &self.start
    }

    fn unset(&mut self, data: &mut App) {
        data.moving = false;
        data.by_hand = None;
        data.bar_pressed = None;
    }
}

/// A move or resize held by a finger, until it lifts or the touchscreen cancels it. The program the finger went down on hears
/// nothing of that finger meanwhile but its lift at the end (which ends its touch point there); fingers already down go on to
/// their programs, and one put down meanwhile reaches none (as during a finger's drag, Smithay's).
pub struct ByFinger<F> {
    pub start: TouchStart<App>,
    pub what: F,
    /// another finger's change was passed on since the last frame: only then is the frame (Smithay takes a frame with nothing
    /// before it for a mistake)
    told: bool,
}

impl<F> ByFinger<F> {
    pub fn new(start: TouchStart<App>, what: F) -> ByFinger<F> {
        ByFinger { start, what, told: false }
    }
}

impl<F: Follow> TouchGrab<App> for ByFinger<F> {
    fn down(&mut self, _data: &mut App, _handle: &mut TouchInnerHandle<'_, App>, _focus: Under, _event: &touch::DownEvent) {}

    fn up(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>, event: &touch::UpEvent) {
        handle.up(data, event);
        self.told = true;
        if event.slot == self.start.slot {
            handle.unset_grab(self, data);
        }
    }

    fn motion(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>, focus: Under, event: &touch::MotionEvent) {
        if event.slot == self.start.slot {
            self.what.follow(data, event.location - self.start.location);
        } else {
            handle.motion(data, focus, event);
            self.told = true;
        }
    }

    fn frame(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>) {
        if std::mem::take(&mut self.told) {
            handle.frame(data);
        }
    }

    fn cancel(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>) {
        handle.cancel(data);
        handle.unset_grab(self, data);
    }

    fn shape(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>, event: &touch::ShapeEvent) {
        if event.slot != self.start.slot {
            handle.shape(data, event);
            self.told = true;
        }
    }

    fn orientation(&mut self, data: &mut App, handle: &mut TouchInnerHandle<'_, App>, event: &touch::OrientationEvent) {
        if event.slot != self.start.slot {
            handle.orientation(data, event);
            self.told = true;
        }
    }

    fn start_data(&self) -> &TouchStart<App> {
        &self.start
    }

    fn unset(&mut self, data: &mut App) {
        data.moving = false;
        data.by_hand = None;
    }
}

/// A move or resize held by the pen's tip on a tablet-v2 program, until it lifts or the pen leaves the glass. The program
/// hears nothing of the pen meanwhile (it was told the tool left when this began); once the tip lifts the pen is its again
/// if it is still over it.
pub struct ByPen<F> {
    pub start: PenStart<App>,
    pub what: F,
}

impl<F: Follow> TabletToolGrab<App> for ByPen<F> {
    fn start_data(&self) -> &PenStart<App> {
        &self.start
    }

    fn proximity_in(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, _focus: Under, event: &pen::ProximityInEvent) {
        handle.proximity_in(data, None, event);
    }

    fn proximity_out(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::ProximityOutEvent) {
        handle.proximity_out(data, event);
        handle.unset_grab(self, data, event.serial, event.time, false);
    }

    fn motion(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, _focus: Under, event: &pen::MotionEvent) {
        handle.motion(data, None, event);
        self.what.follow(data, event.location - self.start.location);
    }

    fn down(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::DownEvent) {
        handle.down(data, event);
    }

    fn up(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::UpEvent) {
        handle.up(data, event);
        handle.unset_grab(self, data, event.serial, event.time, true);
    }

    fn button(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::ButtonEvent) {
        handle.button(data, event);
    }

    fn axis(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, frame: pen::AxisFrame) {
        handle.axis(data, frame);
    }

    fn frame(&mut self, data: &mut App, handle: &mut TabletToolInnerHandle<'_, App>, time: InputTime) {
        handle.frame(data, time);
    }

    fn unset(&mut self, data: &mut App) {
        data.moving = false;
        data.by_hand = None;
    }
}

/// A program's drag (Smithay's drag and drop grab, `grab`) held by a pointer button, a finger or the pen's tip (`by`). Smithay
/// tells a drag's end (`DndGrabHandler::dropped`, `cancelled`) without saying whose it was, and a drag ends only within a call to
/// its grab, which comes through here: `App::drag_by` says whose for that call, so only that device's drag ends (state.rs).
pub struct DragGrab<G> {
    pub grab: G,
    pub by: GrabType,
}

/// Each call passed on to the drag's own grab, with `App::drag_by` saying whose drag it is meanwhile.
macro_rules! as_the_drag {
    ($($call:ident($($arg:ident: $ty:ty),*);)*) => {$(
        fn $call(&mut self, data: &mut App, $($arg: $ty),*) {
            let outer = data.drag_by.replace(self.by);
            self.grab.$call(data, $($arg),*);
            data.drag_by = outer;
        }
    )*};
}

impl<G: PointerGrab<App>> PointerGrab<App> for DragGrab<G> {
    as_the_drag! {
        motion(handle: &mut PointerInnerHandle<'_, App>, focus: Under, event: &MotionEvent);
        relative_motion(handle: &mut PointerInnerHandle<'_, App>, focus: Under, event: &RelativeMotionEvent);
        button(handle: &mut PointerInnerHandle<'_, App>, event: &ButtonEvent);
        axis(handle: &mut PointerInnerHandle<'_, App>, details: AxisFrame);
        frame(handle: &mut PointerInnerHandle<'_, App>);
        gesture_swipe_begin(handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeBeginEvent);
        gesture_swipe_update(handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeUpdateEvent);
        gesture_swipe_end(handle: &mut PointerInnerHandle<'_, App>, event: &GestureSwipeEndEvent);
        gesture_pinch_begin(handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchBeginEvent);
        gesture_pinch_update(handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchUpdateEvent);
        gesture_pinch_end(handle: &mut PointerInnerHandle<'_, App>, event: &GesturePinchEndEvent);
        gesture_hold_begin(handle: &mut PointerInnerHandle<'_, App>, event: &GestureHoldBeginEvent);
        gesture_hold_end(handle: &mut PointerInnerHandle<'_, App>, event: &GestureHoldEndEvent);
        unset();
    }

    fn start_data(&self) -> &PointerStart<App> {
        self.grab.start_data()
    }
}

impl<G: TouchGrab<App>> TouchGrab<App> for DragGrab<G> {
    as_the_drag! {
        down(handle: &mut TouchInnerHandle<'_, App>, focus: Under, event: &touch::DownEvent);
        up(handle: &mut TouchInnerHandle<'_, App>, event: &touch::UpEvent);
        motion(handle: &mut TouchInnerHandle<'_, App>, focus: Under, event: &touch::MotionEvent);
        frame(handle: &mut TouchInnerHandle<'_, App>);
        cancel(handle: &mut TouchInnerHandle<'_, App>);
        shape(handle: &mut TouchInnerHandle<'_, App>, event: &touch::ShapeEvent);
        orientation(handle: &mut TouchInnerHandle<'_, App>, event: &touch::OrientationEvent);
        unset();
    }

    fn start_data(&self) -> &TouchStart<App> {
        self.grab.start_data()
    }
}

impl<G: TabletToolGrab<App>> TabletToolGrab<App> for DragGrab<G> {
    as_the_drag! {
        proximity_in(handle: &mut TabletToolInnerHandle<'_, App>, focus: Under, event: &pen::ProximityInEvent);
        proximity_out(handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::ProximityOutEvent);
        motion(handle: &mut TabletToolInnerHandle<'_, App>, focus: Under, event: &pen::MotionEvent);
        down(handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::DownEvent);
        up(handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::UpEvent);
        button(handle: &mut TabletToolInnerHandle<'_, App>, event: &pen::ButtonEvent);
        axis(handle: &mut TabletToolInnerHandle<'_, App>, frame: pen::AxisFrame);
        frame(handle: &mut TabletToolInnerHandle<'_, App>, time: InputTime);
        unset();
    }

    fn start_data(&self) -> &PenStart<App> {
        self.grab.start_data()
    }
}
