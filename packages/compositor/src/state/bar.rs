//! A decorated window's controls: where they go (corners.rs decides it from the window's top strip) and the bar a window gets
//! when neither top corner is free (YGG-225). The backends draw each due window's top strip on its own and hand it to
//! `corner_found`; a single timer wakes the compositor when the next look is due, so nothing runs while nothing changes.

use std::time::Instant;

use smithay::backend::renderer::element::Id;
use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};

use super::{bar_height, set_bar_height, surface_of, win_has, window_geometry, window_size, x11_place, App};
use crate::corners::{self, Corner, Place, BAR_H};

/// How high a strip is looked at: the pill and the room kept around it.
pub const STRIP_H: i32 = crate::deco::PILL_H + 12;

/// The bar's look: its element id (the same each frame, so only a change is drawn again) and colour, kept with the window.
struct BarLook(Id);

impl App {
    /// Where a window's controls are (the corner on their side until its strip has been looked at).
    pub(super) fn controls_place(&self, w: &Window) -> Place {
        surface_of(w).and_then(|s| self.corners.get(&s).map(|c| c.place)).unwrap_or(Place::Chosen)
    }

    /// Whether controls at `place` are at the window's left.
    pub(super) fn controls_at_left(&self, place: Place) -> bool {
        (self.look.side == yggdrasil_conf::ButtonSide::Left) != (place == Place::Other)
    }

    /// The other side was chosen: every window's controls start there anew, and a bar is there again only when it is needed.
    pub(super) fn controls_change_sides(&mut self) {
        self.corners.clear();
        self.bars.clear();
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            self.apply_bar(&w);
        }
        self.wake();
    }

    /// The bar a window should have: `BAR_H` when its controls went to a bar and it is decorated, nothing while full screen.
    pub(super) fn wanted_bar(&self, w: &Window, full_screen: bool) -> i32 {
        let decorated = surface_of(w).is_some_and(|s| self.decorated.contains(&s));
        if decorated && !full_screen && self.controls_place(w) == Place::Bar {
            BAR_H
        } else {
            0
        }
    }

    /// Give a window the bar it should have now, keeping its outer rectangle: the bar comes out of its picture's height. A
    /// window whose bar does not change is left alone.
    pub(super) fn apply_bar(&mut self, w: &Window) {
        let want =
            self.wanted_bar(w, win_has(w, smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Fullscreen));
        if bar_height(w) == want {
            return;
        }
        let Some(loc) = self.space.element_location(w) else {
            set_bar_height(w, want);
            return;
        };
        let size = window_size(w);
        set_bar_height(w, want);
        if let Some(t) = w.toplevel() {
            t.with_pending_state(|s| s.size = Some(super::sent_size(w, size)));
            t.send_pending_configure();
        } else {
            x11_place(w, loc, size);
        }
        self.relocate(w, loc);
        self.wake();
    }

    /// A window that no longer gets the compositor's controls: its bar goes (its picture gets the height back) and nothing of
    /// its corners is kept.
    pub(super) fn no_more_controls(&mut self, surface: &WlSurface) {
        self.corners.remove(surface);
        let w = self.space.elements().find(|w| surface_of(w).as_ref() == Some(surface)).cloned();
        if let Some(w) = w {
            self.apply_bar(&w);
        }
    }

    /// The bar of a window that has one, in screen coordinates, with its element id and colour.
    pub(super) fn bar_strip(&self, w: &Window) -> Option<(Rectangle<i32, Logical>, Id, [u8; 3])> {
        let b = bar_height(w);
        if b <= 0 || !self.bar_visible(w) {
            return None;
        }
        let loc = self.space.element_location(w)?;
        let size = window_geometry(w).size;
        let color = surface_of(w).and_then(|s| self.corners.get(&s).map(|c| c.color)).unwrap_or([0, 0, 0]);
        let id = w.user_data().get_or_insert(|| BarLook(Id::new())).0.clone();
        Some((Rectangle::new(loc, (size.w, b).into()), id, color))
    }

    /// The decorated windows whose top strip is due to be looked at now (new ones are taken in here, to be looked at a moment
    /// after they show). Arms the timer for the next one that is not due yet.
    pub fn corner_jobs(&mut self, now: Instant) -> Vec<Window> {
        let mut due = vec![];
        let mut next: Option<Instant> = None;
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for w in windows {
            let Some(s) = surface_of(&w) else { continue };
            if !self.bar_visible(&w) {
                continue;
            }
            let g = super::picture_geometry(&w);
            if g.size.w <= 0 || g.size.h <= 0 {
                continue;
            }
            let c = self.corners.entry(s).or_insert_with(|| Corner::new(now));
            if c.due((g.size.w, g.size.h), now) {
                due.push(w);
            } else if let Some(at) = c.next() {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        if let Some(at) = next {
            self.arm_corner_timer(at);
        }
        due
    }

    /// What a look at a window's top strip found (`px`: its top `height` rows of `width` pixels at `scale`, B G R X bytes,
    /// `stride` a row): its controls move on when they must, and the bar comes or goes with them.
    pub fn corner_found(&mut self, w: &Window, px: &[u8], stride: usize, (width, height): (usize, usize), scale: f64, now: Instant) {
        let Some(s) = surface_of(w) else { return };
        let g = super::picture_geometry(w);
        let found = corners::decide(px, stride, width, height, scale, self.look.controls, self.look.side);
        let Some(c) = self.corners.get_mut(&s) else { return };
        let moved = c.seen(found, (g.size.w, g.size.h), now);
        if let Some(at) = c.next() {
            self.arm_corner_timer(at);
        }
        if moved {
            self.bars.remove(&s);
            self.apply_bar(w);
            self.wake();
        }
    }

    /// Wake the compositor at `at` to look at the strips that are due then (one timer; an earlier one replaces it).
    fn arm_corner_timer(&mut self, at: Instant) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if self.corner_timer.is_some_and(|t| t <= at && t > Instant::now()) {
            return;
        }
        self.corner_timer = Some(at);
        let _ = self.loop_handle.insert_source(Timer::from_deadline(at), move |_, _, app| {
            if app.corner_timer == Some(at) {
                app.corner_timer = None;
            }
            app.wake();
            TimeoutAction::Drop
        });
    }
}
