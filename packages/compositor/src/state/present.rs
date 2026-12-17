//! Presentation timing for programs (YGG-154): wp_presentation tells a program when its picture reached the screen,
//! wp_fifo_v1 holds a program's next update until its last one is on its way to the screen (a game's vsync without blocking
//! in the driver), and wp_commit_timing_v1 holds an update until the time it names (a video's frame at its time). Smithay
//! keeps the per-surface state and blocks the commits; this file decides when each one is released, and which screen's frame
//! presents which feedback.
//!
//! - **Which surfaces**: only those that use one of the three (`paced`, found as they commit), so a frame walks a handful of
//!   surfaces, not every window's tree.
//! - **Which screen**: the one that times the surface's frames (its primary scan-out output, frames.rs), the program's own
//!   pointer picture the screen under the pointer, and none at all while another terminal has the screens.
//! - **Fifo** is released at the latch: when a frame of that screen is queued (`latched`), or, after a pass that drew nothing,
//!   at the vblank that frame would have gone out at, for the updates that pass showed (`showing_fifo`, then `latch`). Not at
//!   the flip, and not every update the screen shows at that vblank: one the program made after the frame was queued, or
//!   after the pass that drew nothing, would be released before it is ever drawn, and its next update would replace it (a
//!   frame the game made, never shown: YGG-470).
//! - **Timed commits** are released just before the screen draws the frame that goes out at or after their time
//!   (`release_timers`); one timer (`commit_timer`) wakes the screen a refresh before that, and releases those no screen
//!   shows at their time.
//! - **Out of sight** (minimized, on another workspace, covered, behind the lock, on a dark screen, another terminal): fifo is
//!   released and feedback discarded about once a second, by frames.rs's slow pass (`release_hidden`), as their frame
//!   callbacks are. A game out of sight runs at about one frame a second: slow enough to save almost all of its work, not so
//!   slow that one that runs its network or sound from its frame loop times out.
//!
//! The release order and the hidden-surface rules follow anvil, Smithay's example compositor (anvil/src/state.rs
//! `pre_repaint`, `post_repaint`), rewritten for a compositor that draws only on change.

use std::time::Duration;

use smithay::backend::renderer::element::RenderElementStates;
use smithay::desktop::utils::{
    surface_presentation_feedback_flags_from_states, surface_primary_scanout_output, take_presentation_feedback_surface_tree,
    OutputPresentationFeedback, SurfacePresentationFeedback,
};
use smithay::input::pointer::CursorImageStatus;
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::wayland::commit_timing::{CommitTimerBarrierStateUserData, CommitTimerStateUserData};
use smithay::wayland::compositor::{add_pre_commit_hook, with_states, Barrier, CompositorHandler, SurfaceData};
use smithay::wayland::fifo::FifoBarrierCachedState;
use smithay::wayland::presentation::PresentationFeedbackCachedState;

use super::App;
use crate::timing::{self, LATCH_SLOP};

/// Every new surface's commits are looked at before Smithay's own hooks see them: a timed one sets the commit timer.
pub fn watch(surface: &WlSurface) {
    add_pre_commit_hook::<App, _>(surface, |app, _dh, surface| app.commit_coming(surface));
}

/// Whether a surface uses fifo, commit timing or presentation feedback (Smithay keeps their state only for those that do).
fn uses_timing(data: &SurfaceData) -> bool {
    data.cached_state.has::<FifoBarrierCachedState>()
        || data.cached_state.has::<PresentationFeedbackCachedState>()
        || data.data_map.get::<CommitTimerBarrierStateUserData>().is_some()
}

/// Whether a surface waits on something the slow pass gives: its fifo barrier not released, or feedback not yet answered.
fn waits(data: &SurfaceData) -> bool {
    (data.cached_state.has::<FifoBarrierCachedState>()
        && data.cached_state.get::<FifoBarrierCachedState>().current().barrier.as_ref().is_some_and(|b| !b.is_signaled()))
        || (data.cached_state.has::<PresentationFeedbackCachedState>()
            && !data.cached_state.get::<PresentationFeedbackCachedState>().current().callbacks.is_empty())
}

/// Releases a surface's fifo barrier (its last update is latched): Some(its program) when one was waiting.
fn release_fifo(surface: &WlSurface, data: &SurfaceData) -> Option<Client> {
    if !data.cached_state.has::<FifoBarrierCachedState>() {
        return None;
    }
    let barrier = data.cached_state.get::<FifoBarrierCachedState>().current().barrier.take()?;
    barrier.signal();
    surface.client()
}

/// The fifo updates a pass that drew nothing showed: each surface with its update's barrier (`showing_fifo`, `latch`).
pub type ShownFifo = Vec<(WlSurface, Barrier)>;

fn add(clients: &mut Vec<Client>, c: Option<Client>) {
    if let Some(c) = c.filter(|c| !clients.contains(c)) {
        clients.push(c);
    }
}

impl App {
    /// The screen a surface is shown on now (see the file's notes); None: out of sight.
    fn shown_on(&self, surface: &WlSurface, data: &SurfaceData) -> Option<Output> {
        if self.session_paused {
            return None;
        }
        if let CursorImageStatus::Surface(s) = &self.cursor.status {
            if s == surface {
                return Some(self.output_at(self.pointer_location));
            }
        }
        surface_primary_scanout_output(surface, data)
    }

    /// The surfaces that use timing, still alive.
    fn paced(&self) -> impl Iterator<Item = &WlSurface> {
        self.paced.iter().filter(|s| s.is_alive())
    }

    /// A commit was applied (`CompositorHandler::commit`): a surface that uses timing is kept in `paced`, and one out of
    /// sight that now waits gets the slow pass going.
    pub fn timing_commit(&mut self, surface: &WlSurface) {
        let (uses, hidden_waits) = with_states(surface, |d| {
            let uses = uses_timing(d);
            (uses, uses && waits(d) && self.shown_on(surface, d).is_none())
        });
        if uses && !self.paced.contains(surface) {
            self.paced.retain(|s| s.is_alive());
            self.paced.push(surface.clone());
        }
        if hidden_waits {
            self.arm_frame_fallback();
        }
    }

    /// A commit is coming (the pre-commit hook, before Smithay's commit timing holds it back): when it carries a timestamp,
    /// the commit timer is set for it. Only arithmetic and a timer here: nothing may be released from inside a commit.
    fn commit_coming(&mut self, surface: &WlSurface) {
        let Some(at) = with_states(surface, |d| {
            let ts = d.data_map.get::<CommitTimerStateUserData>().and_then(|t| t.borrow().timestamp)?;
            // a timestamp that is not a time is due now
            Some(self.wake_at(surface, d, timing::deadline_of(ts).unwrap_or_default(), self.mono_now()))
        }) else {
            return;
        };
        if !self.paced.contains(surface) {
            self.paced.retain(|s| s.is_alive());
            self.paced.push(surface.clone());
        }
        if self.commit_timer.is_none_or(|(t, _)| at < t) {
            self.set_commit_timer(Some(at));
        }
    }

    /// When the commit timer should fire for a commit due at `deadline`: a refresh before the vblank it goes out at, on the
    /// screen that shows it; at its time when no screen does. A time already past is now.
    fn wake_at(&self, surface: &WlSurface, data: &SurfaceData, deadline: Duration, now: Duration) -> Duration {
        match self.shown_on(surface, data) {
            Some(o) => timing::wake_for(timing::vblanks(&o), timing::period(&o), deadline).max(now),
            None => deadline.saturating_sub(LATCH_SLOP).max(now),
        }
    }

    /// The commit timer set for `at` (CLOCK_MONOTONIC), at most `MAX_WAIT` ahead; None takes it away.
    fn set_commit_timer(&mut self, at: Option<Duration>) {
        if let Some((_, token)) = self.commit_timer.take() {
            self.loop_handle.remove(token);
        }
        let Some(at) = at else { return };
        let armed = self.loop_handle.insert_source(Timer::from_duration(timing::timer_delay(at, self.mono_now())), |_, _, app| {
            app.commit_timer = None;
            app.commit_timers_due();
            TimeoutAction::Drop
        });
        self.commit_timer = armed.ok().map(|token| (at, token));
    }

    /// The commit timer fired: the timed commits of surfaces out of sight are released at their time; a screen that shows a
    /// commit due by its next frame is woken to draw it (the draw releases it, `release_timers`). The timer is then set for
    /// the next one, or taken away when none is left.
    fn commit_timers_due(&mut self) {
        let now = self.mono_now();
        let mut clients = vec![];
        let mut screens: Vec<Output> = vec![];
        let mut next: Option<Duration> = None;
        for s in self.paced() {
            with_states(s, |d| {
                let Some(b) = d.data_map.get::<CommitTimerBarrierStateUserData>() else { return };
                let mut b = b.lock().unwrap();
                match self.shown_on(s, d) {
                    None => {
                        let (released, left) = timing::release_due(&mut b, now + LATCH_SLOP);
                        if released {
                            add(&mut clients, s.client());
                        }
                        if let Some(at) = left.map(|d| d.saturating_sub(LATCH_SLOP)) {
                            next = Some(next.map_or(at, |n| n.min(at)));
                        }
                    }
                    Some(o) => {
                        let Some(due) = b.next_deadline().map(|ts| timing::deadline_of(ts).unwrap_or_default()) else { return };
                        let wake = timing::wake_for(timing::vblanks(&o), timing::period(&o), due);
                        // the screen's draw has it now; a refresh on, it is looked at again in case that draw did not come
                        let at = match wake <= now {
                            true => {
                                if !screens.contains(&o) {
                                    screens.push(o.clone());
                                }
                                now + timing::period(&o)
                            }
                            false => wake,
                        };
                        next = Some(next.map_or(at, |n| n.min(at)));
                    }
                }
            });
        }
        if !screens.is_empty() {
            self.wake_outputs(&screens, false);
        }
        self.unblock(clients);
        self.set_commit_timer(next);
    }

    /// The programs whose commits were released go on: their held commits are applied (each runs `commit`, so never with a
    /// backend borrowed or a layer map locked).
    fn unblock(&mut self, clients: Vec<Client>) {
        let dh = self.display_handle.clone();
        for c in clients {
            self.client_compositor_state(&c).blocker_cleared(self, &dh);
        }
    }

    /// Before `output` draws a frame that goes out at `target`: the timed commits it shows that are due by then are released,
    /// so the frame has them.
    pub fn release_timers(&mut self, output: &Output, target: Duration) {
        let mut clients = vec![];
        for s in self.paced() {
            with_states(s, |d| {
                let Some(b) = d.data_map.get::<CommitTimerBarrierStateUserData>() else { return };
                if self.shown_on(s, d).as_ref() == Some(output) && timing::release_due(&mut b.lock().unwrap(), target + LATCH_SLOP).0 {
                    add(&mut clients, s.client());
                }
            });
        }
        self.unblock(clients);
    }

    /// The feedback a frame of `output` (drawn with `states`) answers: that of each surface it shows, zero-copy where the
    /// surface's own buffer went to the screen. Taken after `update_primary_scanout`, before the frame is queued.
    pub fn take_feedback(&self, output: &Output, states: &RenderElementStates) -> OutputPresentationFeedback {
        let mut feedback = OutputPresentationFeedback::new(output);
        for s in self.paced() {
            // each surface for itself (a subsurface that uses timing is in `paced` too)
            take_presentation_feedback_surface_tree(
                s,
                &mut feedback,
                |x, d| (x == s).then(|| self.shown_on(x, d)).flatten(),
                |x, _| surface_presentation_feedback_flags_from_states(x, None, states),
            );
        }
        feedback
    }

    /// A frame of `output` is queued: the fifo updates it shows are latched, and each program may make its next one.
    pub fn latched(&mut self, output: &Output) {
        let mut clients = vec![];
        for s in self.paced() {
            with_states(s, |d| {
                if self.shown_on(s, d).as_ref() == Some(output) {
                    add(&mut clients, release_fifo(s, d));
                }
            });
        }
        self.unblock(clients);
    }

    /// A pass of `output` drew nothing: the fifo updates it shows now, which the vblank it would have gone out at latches
    /// (`latch`). An update made after this pass is not among them: it waits for the frame that draws it.
    pub fn showing_fifo(&self, output: &Output) -> ShownFifo {
        self.paced()
            .filter_map(|s| {
                with_states(s, |d| {
                    if self.shown_on(s, d).as_ref() != Some(output) || !d.cached_state.has::<FifoBarrierCachedState>() {
                        return None;
                    }
                    let b = d.cached_state.get::<FifoBarrierCachedState>().current().barrier.clone()?;
                    (!b.is_signaled()).then(|| (s.clone(), b))
                })
            })
            .collect()
    }

    /// The vblank a pass that drew nothing would have gone out at: the fifo updates it showed (`showing_fifo`) are latched,
    /// and each program may make its next one.
    pub fn latch(&mut self, shown: ShownFifo) {
        let mut clients = vec![];
        for (s, b) in shown.into_iter().filter(|(_, b)| !b.is_signaled()) {
            b.signal();
            if s.is_alive() {
                // taken off the surface while it is still its update's, as `release_fifo` takes it
                with_states(&s, |d| {
                    let mut st = d.cached_state.get::<FifoBarrierCachedState>();
                    if st.current().barrier.as_ref() == Some(&b) {
                        st.current().barrier = None;
                    }
                });
                add(&mut clients, s.client());
            }
        }
        self.unblock(clients);
    }

    /// The slow pass's tick (frames.rs, about once a second): each surface out of sight has its fifo update released, and
    /// its feedback discarded once it was out of sight at the tick before too (a window that has only just come has no screen
    /// until it is first drawn, a moment later).
    pub fn release_hidden(&mut self) {
        let mut clients = vec![];
        let mut hidden = vec![];
        for s in self.paced() {
            with_states(s, |d| {
                if self.shown_on(s, d).is_some() {
                    return;
                }
                add(&mut clients, release_fifo(s, d));
                if self.hidden_before.contains(s) && d.cached_state.has::<PresentationFeedbackCachedState>() {
                    // dropped: each one is told it was discarded
                    drop(SurfacePresentationFeedback::from_states(d, Kind::empty()));
                }
                hidden.push(s.clone());
            });
        }
        self.paced.retain(|s| s.is_alive());
        self.hidden_before = hidden;
        self.unblock(clients);
    }

    /// Whether a surface out of sight waits for the slow pass (frames.rs arms it while one does).
    pub(super) fn waits_hidden(&self) -> bool {
        self.paced().any(|s| with_states(s, |d| waits(d) && self.shown_on(s, d).is_none()))
    }
}
