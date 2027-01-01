//! Frame callbacks per screen (YGG-151). Each surface is timed by one screen, its primary scan-out output: the screen that
//! drew the most of it, kept steady for a window straddling two (`pacing::steady_switch`). A screen sends the callbacks of
//! the surfaces it times when its frame is shown, or, after a pass that drew nothing, at the vblank it would have been shown
//! at. A commit made after that frame was queued gets its callback with it too, a refresh before it is shown, on purpose: it is
//! drawn right at that flip, and a screen is drawn as soon as its first program commits, so a slower program beside it always
//! comes after the frame was queued. Kept back until the flip that shows it, it would draw every second refresh only
//! (measured: both at half the rate, YGG-447). A surface no screen times (covered by an opaque window, on a dark screen,
//! behind the lock, on no screen, in a window that is minimized or on another workspace) gets one only when it is overdue, about once a second; a fallback timer, the
//! slow pass, keeps that going while such a surface asks and no screen flips. A wallpaper (a surface on the background layer)
//! and a lock screen's surface are not among them: they get a callback only when a screen shows them, so that they can wait for
//! it and draw nothing that nobody sees (YGG-612). The same tick releases the fifo updates and
//! discards the feedback of surfaces out of sight (present.rs, YGG-154).
//!
//! Every callback is timed on `App::frame_clock` (CLOCK_MONOTONIC), so the overdue rule compares like with like.
//!
//! `update_primary_scanout` and `send_frames_on` are adapted from anvil, Smithay's example compositor
//! (anvil/src/state.rs: `update_primary_scanout_output` and `post_repaint`). This file is part of Yggdrasil (MPL-2.0); the
//! adapted parts keep Smithay's notice:
//
// MIT License
//
// Copyright (c) 2017 Victor Berger and Victoria Brekenfeld
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use std::cell::RefCell;
use std::time::Duration;

use std::cell::Cell;

use smithay::backend::renderer::element::{Id, RenderElementPresentationState, RenderElementState, RenderElementStates};
use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
use smithay::desktop::utils::{
    send_frames_surface_tree, surface_primary_scanout_output, update_surface_primary_scanout_output, with_surfaces_surface_tree,
};
use smithay::desktop::{layer_map_for_output, LayerSurface, PopupManager, Window};
use smithay::input::pointer::CursorImageStatus;
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::compositor::{SurfaceAttributes, SurfaceData};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::shell::wlr_layer::Layer;

use super::App;

/// How long a surface no screen times waits between frame callbacks: Smithay's overdue rule sends one once this much has
/// passed since its last.
pub const FRAME_THROTTLE: Duration = Duration::from_secs(1);

/// The states of a screen's last render, kept with its output. Smithay keeps, with each surface, the state of the screen
/// drawn last, also when the other screen won its compare; the compare reads the area on the screen that times the surface
/// from here instead, so a faster screen drawing twice in a row cannot take a window it shows less of.
struct LastStates(RefCell<RenderElementStates>);

/// How much of the surface `id` a screen's last render showed: 0 when it was not drawn there, or the screen has not drawn.
fn area_on(output: &Output, id: &Id) -> usize {
    output
        .user_data()
        .get::<LastStates>()
        .and_then(|l| l.0.borrow().element_render_state(id.clone()))
        .filter(|s| s.presentation_state != RenderElementPresentationState::Skipped)
        .map_or(0, |s| s.visible_area)
}

/// A screen's refresh in mHz (60 Hz when it has no mode).
fn refresh_of(output: &Output) -> i32 {
    output.current_mode().map_or(60_000, |m| m.refresh)
}

/// `pacing::steady_switch` as Smithay's compare, for the surface `id` drawn on `next` with `drawn`; `current` times it now.
/// `still_on`: whether the surface is still on `current`. A window moved off it shows nothing there any more, whatever that
/// screen's last render showed: the screen it went to takes it at once, before the old one draws without it (Smithay then
/// clears it, and with no screen timing it the window would wait for the fallback's second).
fn steady<'a>(
    id: &Id,
    still_on: bool,
    current: &'a Output,
    _kept: &'a RenderElementState,
    next: &'a Output,
    drawn: &'a RenderElementState,
) -> &'a Output {
    let shown = if still_on { area_on(current, id) } else { 0 };
    match crate::pacing::steady_switch(shown, refresh_of(current), drawn.visible_area, refresh_of(next)) {
        true => next,
        false => current,
    }
}

/// `update_primary_scanout`'s step for each surface of one element drawn on `output`; `on` tells whether the element is
/// still on a screen.
fn take<'a>(
    output: &'a Output,
    states: &'a RenderElementStates,
    on: &'a dyn Fn(&Output) -> bool,
) -> impl FnMut(&WlSurface, &SurfaceData) + 'a {
    move |surface, data| {
        let id = Id::from(surface);
        update_surface_primary_scanout_output(surface, output, data, None, states, |c, k, n, d| steady(&id, on(c), c, k, n, d));
    }
}

/// No screen times this surface: only the overdue rule sends it a callback.
fn no_screen(_: &WlSurface, _: &SurfaceData) -> Option<smithay::output::Output> {
    None
}

/// The overdue rule for a panel's surface, and none for a wallpaper: its frame comes when it is seen, and never otherwise.
fn overdue_after(l: &LayerSurface) -> Option<Duration> {
    (l.layer() != Layer::Background).then_some(FRAME_THROTTLE)
}

/// A surface with no picture: Smithay's `send_frames_surface_tree` sends it nothing, nor anything under it.
fn unmapped(data: &SurfaceData) -> bool {
    data.data_map.get::<RendererSurfaceStateUserData>().is_some_and(|d| d.lock().unwrap().view().is_none())
}

/// Whether a surface (or one of its subsurfaces) has asked for a frame callback that a send would give it: a surface with no
/// picture, and what is under it, waits until it shows, so its callbacks never keep the fallback going.
fn asks(surface: &WlSurface) -> bool {
    use smithay::wayland::compositor::{with_surface_tree_downward, TraversalAction};
    let asks = Cell::new(false);
    with_surface_tree_downward(
        surface,
        (),
        |_, data, _| match unmapped(data) {
            true => TraversalAction::SkipChildren,
            false => TraversalAction::DoChildren(()),
        },
        |_, data, _| {
            if !unmapped(data) && !data.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.is_empty() {
                asks.set(true);
            }
        },
        |_, _, _| !asks.get(),
    );
    asks.get()
}

/// `asks` for a window and its pop-ups, as `Window::send_frame` goes through them.
fn window_asks(w: &Window) -> bool {
    w.wl_surface().is_some_and(|s| asks(&s) || PopupManager::popups_for_surface(&s).any(|(p, _)| asks(p.wl_surface())))
}

impl App {
    /// After a render of `output` that gave `states` (the colour filter pass's merged in): each surface drawn there takes it
    /// as the screen that times it, unless `pacing::steady_switch` keeps the one it has; a surface it times that was not drawn
    /// there loses it. A screen that went dark is given empty states, so the surfaces it timed lose it.
    pub fn update_primary_scanout(&self, output: &Output, states: &RenderElementStates) {
        *output.user_data().get_or_insert(|| LastStates(RefCell::new(RenderElementStates::default()))).0.borrow_mut() = states.clone();
        for w in self.space.elements() {
            // where the window is now (a move is not in any screen's last render yet)
            let bbox = self.space.element_bbox(w);
            let on = |o: &Output| bbox.zip(self.space.output_geometry(o)).is_some_and(|(b, g)| b.overlaps(g));
            w.with_surfaces(take(output, states, &on));
        }
        // panels, lock pictures and X11 menus stay on their screens
        let stays = |_: &Output| true;
        for l in layer_map_for_output(output).layers() {
            l.with_surfaces(take(output, states, &stays));
        }
        if let Some(s) = self.lock_surface_on(output) {
            with_surfaces_surface_tree(s, take(output, states, &stays));
        }
        // a drag icon goes with the pointer
        let under = self.output_at(self.pointer_location);
        let with_pointer = |o: &Output| *o == under;
        for (icon, _, _) in self.drag_icons() {
            with_surfaces_surface_tree(icon, take(output, states, &with_pointer));
        }
        for x in &self.overlays {
            if let Some(s) = x.wl_surface() {
                with_surfaces_surface_tree(&s, take(output, states, &stays));
            }
        }
    }

    /// The frame callbacks of `output`, timed `t` on `frame_clock`: when its frame was shown, or after a pass that drew
    /// nothing, at the vblank it would have been shown at. Each surface the screen times gets its callbacks, and so does a
    /// surface no screen times once it is overdue (a wallpaper and a lock screen excepted). Every space element is offered, not only those on this screen, so a
    /// window on no screen still reaches the overdue rule.
    pub fn send_frames_on(&self, output: &Output, t: Duration) {
        let throttle = Some(FRAME_THROTTLE);
        for w in self.space.elements() {
            w.send_frame(output, t, throttle, surface_primary_scanout_output);
        }
        for l in layer_map_for_output(output).layers() {
            l.send_frame(output, t, overdue_after(l), surface_primary_scanout_output);
        }
        if let Some(s) = self.lock_surface_on(output) {
            send_frames_surface_tree(s, output, t, None, surface_primary_scanout_output);
        }
        for (icon, _, _) in self.drag_icons() {
            send_frames_surface_tree(icon, output, t, throttle, surface_primary_scanout_output);
        }
        for x in &self.overlays {
            if let Some(s) = x.wl_surface() {
                send_frames_surface_tree(&s, output, t, throttle, surface_primary_scanout_output);
            }
        }
        // a program's own pointer picture is drawn as a picture, never as an element, so no render gives it a screen: the
        // screen under the pointer times it (an animated pointer waits for these)
        if let CursorImageStatus::Surface(s) = &self.cursor.status {
            if self.output_at(self.pointer_location) == *output {
                send_frames_surface_tree(s, output, t, Some(Duration::ZERO), |_, _| Some(output.clone()));
            }
        }
        // a window being captured (a dock preview, a window shared in a call) goes on drawing while it is covered: the first
        // screen that its pictures draw times it
        for session in &self.capture.sessions {
            if let crate::capture::Source::Window(s) = &session.source {
                let Some(w) = self.space.elements().find(|w| super::is_window_of(w, s)) else { continue };
                if self.window_screens(w).first() == Some(output) {
                    w.send_frame(output, t, Some(Duration::ZERO), |_, _| Some(output.clone()));
                }
            }
        }
        self.arm_frame_fallback();
    }

    /// A window goes out of sight (minimized, or to another workspace): no screen times its surfaces any more, so they get
    /// their frame callbacks, and their fifo updates, from the slow pass.
    pub(super) fn off_screen(&self, w: &Window) {
        let none = RenderElementStates::default();
        w.with_surfaces(|s, d| {
            if let Some(o) = surface_primary_scanout_output(s, d) {
                // a screen whose render no longer has the surface stops timing it
                update_surface_primary_scanout_output(s, &o, d, None, &none, |c, _, _, _| c);
            }
        });
    }

    /// Whether a window (shown, minimized or on another workspace), panel or X11 menu has asked for a frame callback it has not
    /// had.
    fn callbacks_asked(&self) -> bool {
        self.space.elements().any(window_asks)
            || self.minimized.iter().any(window_asks)
            || self.parked.iter().any(|(w, _, _)| window_asks(w))
            || self.space.outputs().any(|o| layer_map_for_output(o).layers().any(|l| overdue_after(l).is_some() && asks(l.wl_surface())))
            || self.overlays.iter().any(|x| x.wl_surface().is_some_and(|s| asks(&s)))
    }

    /// While a surface still asks for a frame callback after a screen sent its own (or went dark), or one out of sight waits
    /// for its fifo update or its feedback, one timer a second later sends the overdue callbacks and gives the rest
    /// (`release_hidden`): no screen's flip may come to. Nothing is armed while nothing asks, so a compositor at rest has no
    /// timer.
    pub fn arm_frame_fallback(&self) {
        if self.frame_fallback.get() || !(self.callbacks_asked() || self.waits_hidden()) {
            return;
        }
        let armed = self.loop_handle.insert_source(Timer::from_duration(FRAME_THROTTLE + Duration::from_millis(1)), |_, _, app| {
            app.frame_fallback.set(false);
            app.send_overdue(app.mono_now());
            app.release_hidden();
            app.arm_frame_fallback();
            TimeoutAction::Drop
        });
        self.frame_fallback.set(armed.is_ok());
    }

    /// The fallback's tick: a frame callback for each surface whose last came `FRAME_THROTTLE` or more ago, and no other.
    fn send_overdue(&self, t: Duration) {
        let throttle = Some(FRAME_THROTTLE);
        // with no screen given for any surface the output passed is never matched: any screen does
        let any = self.output.clone();
        for w in self.space.elements().chain(&self.minimized).chain(self.parked.iter().map(|(w, _, _)| w)) {
            w.send_frame(&any, t, throttle, no_screen);
        }
        for o in self.space.outputs() {
            for l in layer_map_for_output(o).layers() {
                l.send_frame(o, t, overdue_after(l), no_screen);
            }
        }
        for x in &self.overlays {
            if let Some(s) = x.wl_surface() {
                send_frames_surface_tree(&s, &any, t, throttle, no_screen);
            }
        }
    }
}
