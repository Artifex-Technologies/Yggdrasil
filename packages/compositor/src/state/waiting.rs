//! Input that waits for the X server.
//!
//! XWayland works out itself which X11 window a press is for and where in it, from the places it knows and from how it stretches a
//! game that picked a resolution (YGG-481). From the compositor's word until the X server's answer, mostly a few milliseconds,
//! those are the old ones, and a press went to the window behind the game. So a button, a wheel, a finger or the pen put down on an
//! X11 window that the X server does not have as it was last placed (`App::x11_taken`) waits for that, never longer than `X11_WAIT`,
//! and what comes after it waits behind it, keys included: every program hears all of it, once and in its order. Nothing else
//! ever waits. (On a stretched game it goes out as the loop's turn ends: that the game picked another resolution may be read in
//! the same turn.) A press is for what was seen as it was made: when that window is gone by then, or something came over it, nobody
//! hears the press, nor its release.

use super::{App, PtrFocus};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Logical, Rectangle};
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
    /// The X11 window the first of it is for, and whether that one waits longer than the loop's turn it came in.
    on: Option<X11Surface>,
    held: bool,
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
        let taken = || x.user_data().get::<TakenPlace>().is_some_and(|t| t.0.get() == given);
        x.is_override_redirect() || (!x.is_scaling_pending() && taken())
    }

    /// What hears the pointer's buttons and its wheel now: what is under it, or what a grab gives them to.
    pub fn hears_pointer(&self) -> Option<PtrFocus> {
        if self.pointer.is_grabbed() {
            return self.pointer.current_focus();
        }
        self.pointer_target().map(|(f, _)| f)
    }

    /// Whether input that came must wait: behind what waits already, or itself, being `on` an X11 window that the X server does not
    /// have at its place yet, or, as it comes, on a stretched game. Whoever asks then leaves it here (`later`).
    pub fn waits(&mut self, on: Option<PtrFocus>) -> bool {
        if self.waiting.out.is_none() && !self.waiting.input.is_empty() {
            return true;
        }
        let may = self.waiting.out.is_none_or(|until| Instant::now() < until);
        self.waiting.on = match on {
            Some(PtrFocus::X11(x, _))
                if may && x.alive() && (!self.x11_taken(&x) || self.waiting.out.is_none() && x.scaled_from().is_some()) =>
            {
                Some(x)
            }
            _ => None,
        };
        self.waiting.on.is_some()
    }

    /// The X11 window that a press waits for (`waits` just said so); none when it waits only behind others. The press is for that
    /// window alone, as it was seen there when the press was made.
    pub fn waits_for(&self) -> Option<X11Surface> {
        let first = self.waiting.out.is_some() || self.waiting.input.is_empty();
        self.waiting.on.clone().filter(|_| first)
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
        while let Some((until, _)) = self.waiting.input.front() {
            let not_yet = self.waiting.on.as_ref().is_some_and(|x| x.alive() && !self.x11_taken(x));
            if not_yet && !all && Instant::now() < *until {
                if !std::mem::replace(&mut self.waiting.held, true) {
                    // (the end of the wait is a pass of the loop, no more)
                    let _ = self.loop_handle.insert_source(Timer::from_deadline(*until), |_, _, _| TimeoutAction::Drop);
                }
                return;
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
