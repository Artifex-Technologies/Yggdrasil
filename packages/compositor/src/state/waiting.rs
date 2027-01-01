//! Input that waits for the X server.
//!
//! XWayland works out itself which X11 window a press is for and where in it, from the places it knows and from how it stretches a
//! game that picked a resolution (YGG-481). From the compositor's word until the X server's answer, mostly a few milliseconds,
//! those are the old ones, and a press went to the window behind the game. So a button, a wheel, a finger or the pen put down on
//! an X11 window that the X server does not have as it was last placed (`App::x11_taken`), or not in front there yet, as it is
//! drawn (`App::x11_covered`, YGG-609), waits for that, never longer than `X11_WAIT`, and what comes after it waits behind it, keys
//! included: every program hears all of it, once and in its order. Nothing else ever waits. (On a stretched game it goes out as the
//! loop's turn ends: that the game picked another resolution may be read in the same turn.) A press is for what was seen as it was
//! made: when that window is gone by then, or something came over it, nobody hears the press, nor its release.
//!
//! While the X server stands still the wheel waits for it only once (`App::x11_stands_still`): each further turn would hold up the keys
//! behind it, and one that scrolls the wrong window does no harm. A button, a finger or the pen waits each time: a click in a window that nobody
//! sees is worse than one that comes a tenth of a second late.

use super::{App, PtrFocus};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Logical, Point, Rectangle};
use smithay::xwayland::X11Surface;
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long the input for an X11 window waits for the X server to take the window's place, as does the pointer when such a window
/// comes under it (`App::renew_pointer`).
pub const X11_WAIT: Duration = Duration::from_millis(100);

/// The place the X server last said an X11 window has, and the scale X11 programs drew at then (`App::x11_took`).
struct TakenPlace(Cell<(Rectangle<i32, Logical>, f64)>);

/// What is done when input goes out that waited.
type Go = Box<dyn FnOnce(&mut App)>;

/// The input that waits, in the order it came.
#[derive(Default)]
pub struct Waiting {
    /// Until when each may wait, and what it does.
    input: VecDeque<(Instant, Go)>,
    /// The X11 window the first of it is for, with its place on the screen (`hears_pointer`), and whether that one waits longer
    /// than the loop's turn it came in.
    on: Option<(X11Surface, Option<Point<f64, Logical>>)>,
    held: bool,
    /// What the last wait ran out for, as long as the X server does not have it.
    in_vain: Option<(X11Surface, Option<Point<f64, Logical>>)>,
    /// Until when the one that goes out just now could wait.
    out: Option<Instant>,
}

impl App {
    /// The X server has this X11 window here now (its ConfigureNotify; as the window is shown, where the program made it).
    pub fn x11_took(&self, x: &X11Surface, place: Rectangle<i32, Logical>) {
        let taken = (place, self.x11_client_scale());
        x.user_data().get_or_insert(|| TakenPlace(Cell::new(taken))).0.set(taken);
    }

    /// Has the X server taken the place this X11 window was last given, at the scale X11 programs draw at, and does XWayland
    /// stretch it as it should? (A menu places itself: it is where the X server says.)
    pub fn x11_taken(&self, x: &X11Surface) -> bool {
        let given = (x.last_configure(), self.x11_client_scale());
        let taken = || self.x11_last_had(x) == Some(given);
        x.is_override_redirect() || (!x.is_scaling_pending() && taken())
    }

    /// The place the X server last said this X11 window has, and the scale X11 programs drew at then.
    pub fn x11_last_had(&self, x: &X11Surface) -> Option<(Rectangle<i32, Logical>, f64)> {
        x.user_data().get::<TakenPlace>().map(|t| t.0.get())
    }

    /// Was this place on the screen in the X11 window as the X server last said to have it?
    fn x11_had(&self, x: &X11Surface, at: Point<f64, Logical>) -> bool {
        self.x11_last_had(x).is_some_and(|(place, scale)| place.to_f64().contains(at.upscale(self.x11_client_scale() / scale)))
    }

    /// Could XWayland give a press at `at`, on this X11 window as it is drawn, to another one? For a moment it can: until it has
    /// the order (`x11_stack`), and until a window that was moved off that place has left it there too.
    pub fn x11_covered(&mut self, x: &X11Surface, at: Point<f64, Logical>) -> bool {
        let stacked = self.x11_stack();
        let Some(wm) = &self.xwm else { return false };
        if !stacked && wm.may_be_passed_over(x) {
            return true;
        }
        let hidden = self.minimized.iter().chain(self.parked.iter().map(|(w, ..)| w));
        // (from the back: what comes after it is drawn in front of it, and is not there now)
        let mut windows = hidden.chain(self.space.elements()).filter_map(|w| w.x11_surface()).chain(&self.overlays);
        let mut in_front = false;
        windows.any(|w| {
            if w == x {
                in_front = true;
                return false;
            }
            let there = match in_front {
                true => !self.x11_taken(w) && self.x11_had(w, at),
                false => self.overlay_rect(w).to_f64().contains(at) || self.x11_had(w, at),
            };
            there && wm.may_be_above(w, x)
        })
    }

    /// Does the X server have this X11 window as it is drawn, and in front `at` that place, if one matters?
    pub fn x11_ready(&mut self, x: &X11Surface, at: Option<Point<f64, Logical>>) -> bool {
        self.x11_taken(x) && !at.is_some_and(|at| self.x11_covered(x, at))
    }

    /// Has input or the window manager waited for the X server in vain, and it has not answered since?
    pub fn x11_stands_still(&self) -> bool {
        self.waiting.in_vain.is_some() || self.xwm.as_ref().is_some_and(|wm| wm.is_silent())
    }

    /// What hears the pointer's buttons and its wheel now: what is under it, and where that is, or what a grab gives them to
    /// (wherever it is: while a button is held the X server too gives all of it to the window that got the press).
    pub fn hears_pointer(&self) -> Option<(PtrFocus, Option<Point<f64, Logical>>)> {
        if self.pointer.is_grabbed() {
            return self.pointer.current_focus().map(|f| (f, None));
        }
        self.pointer_target().map(|(f, _)| (f, Some(self.pointer_location)))
    }

    /// Whether input that came must wait: behind what waits already, or itself, being `on` an X11 window that the X server does not
    /// have yet as it is drawn, or, as it comes, on a stretched game. Whoever asks then leaves it here (`later`).
    pub fn waits(&mut self, on: Option<(PtrFocus, Option<Point<f64, Logical>>)>) -> bool {
        if self.waiting.out.is_none() && !self.waiting.input.is_empty() {
            return true;
        }
        let may = self.waiting.out.is_none_or(|until| Instant::now() < until);
        self.waiting.on = match on {
            Some((PtrFocus::X11(x, _), at))
                if may && x.alive() && (!self.x11_ready(&x, at) || self.waiting.out.is_none() && x.scaled_from().is_some()) =>
            {
                Some((x, at))
            }
            _ => None,
        };
        self.waiting.on.is_some()
    }

    /// The X11 window that a press waits for (`waits` just said so); none when it waits only behind others. The press is for that
    /// window alone, as it was seen there when the press was made.
    pub fn waits_for(&self) -> Option<X11Surface> {
        let first = self.waiting.out.is_some() || self.waiting.input.is_empty();
        self.waiting.on.as_ref().filter(|_| first).map(|(x, _)| x.clone())
    }

    /// `go` is done when its turn comes (`let_input_go`).
    pub fn later(&mut self, go: impl FnOnce(&mut App) + 'static) {
        let until = self.waiting.out.unwrap_or_else(|| Instant::now() + X11_WAIT);
        if self.waiting.out.is_none() && !self.waiting.input.is_empty() {
            self.waiting.input.push_back((until, Box::new(go)));
            return;
        }
        self.waiting.input.push_front((until, Box::new(go)));
    }

    /// The input that waited goes out, one after the other: when the X server has the window the first of it is for, when that
    /// window is gone, when it waited long enough, or `all` of it at once.
    pub fn let_input_go(&mut self, all: bool) {
        if self.waiting.in_vain.clone().is_some_and(|(x, at)| !x.alive() || !x.is_mapped() || self.x11_ready(&x, at)) {
            self.waiting.in_vain = None;
            if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
                eprintln!("the X server answers again");
            }
        }
        while let Some((until, _)) = self.waiting.input.front() {
            let until = *until;
            let not_yet = self.waiting.on.clone().is_some_and(|(x, at)| x.alive() && !self.x11_ready(&x, at));
            if not_yet && !all && Instant::now() < until {
                if !std::mem::replace(&mut self.waiting.held, true) {
                    // (the end of the wait is a pass of the loop, no more)
                    let _ = self.loop_handle.insert_source(Timer::from_deadline(until), |_, _, _| TimeoutAction::Drop);
                }
                return;
            }
            if not_yet && !all {
                self.waiting.in_vain = self.waiting.on.take();
                // what goes out now may ask it something: that does not wait as well
                if let Some(wm) = &self.xwm {
                    wm.waited_in_vain();
                }
            }
            let Some((until, go)) = self.waiting.input.pop_front() else { return };
            if std::mem::take(&mut self.waiting.held) && std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
                let left = until.saturating_duration_since(Instant::now());
                eprintln!("input waited {:?} for the X server", X11_WAIT.saturating_sub(left));
            }
            self.waiting.on = None;
            self.waiting.out = Some(if all { Instant::now() } else { until });
            go(self);
            self.waiting.out = None;
        }
    }
}
