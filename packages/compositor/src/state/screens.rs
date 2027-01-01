//! Which screens a program's commit changes, so that only those are drawn (`App::commit`; YGG-448, YGG-465).
//!
//! A window's screens are worked out from where the compositor draws it (`App::goal`, `App::reach`, the same for `scene`), not
//! from Smithay's `Space`: that one believes any shadow an X11 window names, and knows nothing of the compositor's bar, border
//! and shadow. A commit draws
//! - the screens the window's picture and its menus are on now, and those whose last picture has them (`DrawnOn`, noted as a
//!   screen is drawn: one that waits for its vblank keeps showing the old place until then);
//! - when the window moved or changed size since it was drawn, those its border, shadow and controls reach or reached as well. At
//!   rest they stay as they are, so a window that lies close to another screen does not draw that one with every picture;
//! - while it slides, grows or fades, every screen between where it is and where it goes.
//!
//! A screen too many costs a pass that draws nothing and holds that screen for a refresh (pacing.rs); one too few shows an old
//! picture. So where it is not known, every screen is drawn.

use std::cell::RefCell;

use smithay::desktop::utils::bbox_from_surface_tree;
use smithay::desktop::{layer_map_for_output, PopupManager, Window, WindowSurfaceType};
use smithay::output::{Output, WeakOutput};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};
use smithay::xwayland::X11Surface;

use super::{asked_size, is_window_of, picture_geometry, win_has, window_geometry, App};
use crate::guests::{self, Guest};
use crate::look::{RectF, WinLook};

/// The screens whose last picture has a window or an X11 menu on it: whether the picture itself (or a menu of the window's), or
/// only the window's border, shadow or controls.
#[derive(Default)]
pub struct DrawnOn(Vec<(WeakOutput, bool)>);

impl DrawnOn {
    /// The screen was drawn: with it on it (`Some`, as above), or without.
    fn drew(&mut self, output: &Output, how: Option<bool>) {
        self.0.retain(|(o, _)| o.is_alive() && o != output);
        self.0.extend(how.map(|picture| (output.downgrade(), picture)));
    }

    fn on(&self, output: &Output) -> Option<bool> {
        self.0.iter().find(|(o, _)| o == output).map(|(_, picture)| *picture)
    }
}

/// What a window drawn at some place covers.
struct Reach {
    window: RectF,
    /// its menus and a guest's tag, which may reach past it
    menus: Vec<RectF>,
    /// with its border, shadow and controls
    around: RectF,
}

/// How far rounding to a screen's pixels can move a menu, in logical pixels (its place is the sum of a few rounded ones).
const ROUNDED: f64 = 2.0;

impl Reach {
    /// All the window covers on its way from there to here.
    fn and_from(mut self, there: Reach) -> Reach {
        self.window = self.window.with(there.window);
        self.around = self.around.with(there.around);
        self.menus = self.menus.into_iter().zip(there.menus).map(|(a, b)| a.with(b)).collect();
        self
    }

    /// Whether it is on a screen that is at `screen`: the picture or a menu, or only what is around it (`DrawnOn`).
    /// `fractional`: the screen's scale is no whole number.
    fn on(&self, screen: Rectangle<i32, Logical>, fractional: bool) -> Option<bool> {
        let slack = if fractional { ROUNDED } else { 0.0 };
        if self.window.overlaps(screen) || self.menus.iter().any(|m| m.grown(slack).overlaps(screen)) {
            return Some(true);
        }
        self.around.overlaps(screen).then_some(false)
    }
}

/// Whether a window is drawn without border, rounding and shadow.
pub(super) fn square(w: &Window) -> bool {
    win_has(w, xdg_toplevel::State::Fullscreen) || win_has(w, xdg_toplevel::State::Maximized)
}

/// A window's look (look.rs), kept with it.
pub(super) fn look_of(w: &Window) -> &RefCell<WinLook> {
    w.user_data().get_or_insert(RefCell::<WinLook>::default)
}

/// How a window was last drawn, kept with it.
#[derive(Default)]
struct Drawn {
    on: DrawnOn,
    square: bool,
}

fn drawn(w: &Window) -> &RefCell<Drawn> {
    w.user_data().get_or_insert(RefCell::<Drawn>::default)
}

impl App {
    /// Where a window should be drawn: its place, with the size the compositor asked for while the program has not drawn it yet,
    /// and shrunk when it will not fit its screen (`fit_scale`). None: there is nothing to draw (it waits for its first picture).
    pub(super) fn goal(&self, w: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(w)?;
        let size = window_geometry(w).size;
        if size.w <= 0 || size.h <= 0 {
            return None;
        }
        let fit = self.fit_scale(w);
        let shown = if fit < 1.0 { size.to_f64().upscale(fit).to_i32_round() } else { size };
        Some(Rectangle::new(loc, asked_size(w).unwrap_or(shown)))
    }

    /// What a window covers when it is drawn at `rect` (as `scene` draws it).
    fn reach(&self, w: &Window, rect: RectF, square: bool) -> Reach {
        let guest = Guest::of_window(w);
        let geo = window_geometry(w);
        let (sx, sy) = crate::look::stretch(rect, geo.size);
        let frame = if guest.is_some() { guests::FRAME as f64 } else { 0.0 };
        let slack = frame + if (sx, sy) == (1.0, 1.0) { 0.0 } else { ROUNDED };
        let mut menus = vec![];
        if let Some(t) = w.toplevel() {
            let own = picture_geometry(w).loc - geo.loc;
            for (popup, offset) in PopupManager::popups_for_surface(t.wl_surface()) {
                let b = bbox_from_surface_tree(popup.wl_surface(), own + offset - popup.geometry().loc);
                if b.size.w > 0 && b.size.h > 0 {
                    let (x, y) = (rect.x + b.loc.x as f64 * sx, rect.y + b.loc.y as f64 * sy);
                    menus.push(RectF { x, y, w: b.size.w as f64 * sx, h: b.size.h as f64 * sy }.grown(slack));
                }
            }
        }
        if let Some((g, fonts)) = guest.as_ref().zip(self.fonts.as_ref()) {
            let full = win_has(w, xdg_toplevel::State::Fullscreen);
            menus.push(RectF::of(guests::tag_rect(fonts, &g.name, rect.rounded(), full, self.tag_room(w)).0));
        }
        // (a pixel more: both are rounded to the screen's)
        let border = guest.map_or(self.look.border, |g| g.look(&self.look).border);
        let around = if square { rect } else { rect.grown((border + self.look.shadow_range + 1) as f64) };
        // the controls of a window narrower than they are (they stand where the window goes to, also while it is on its way)
        let around = self.bar_rect(w).map_or(around, |controls| around.with(RectF::of(controls)));
        Reach { window: rect, menus, around }
    }

    /// The screens that `on` picks, each with its place.
    fn screens_where(&self, on: impl Fn(&Output, Rectangle<i32, Logical>) -> bool) -> Vec<Output> {
        self.space.outputs().filter(|o| self.space.output_geometry(o).is_some_and(|g| on(o, g))).cloned().collect()
    }

    /// The screens a window's commit can change, or the next frame of its animation (see the file's notes).
    pub(super) fn window_screens(&self, w: &Window) -> Vec<Output> {
        let (look, drawn) = (look_of(w).borrow(), drawn(w).borrow());
        let square = square(w);
        let goal = self.goal(w).map(RectF::of);
        let rests = goal.is_some_and(|g| crate::look::rests(&look, g) && drawn.square == square);
        let reach = goal.map(|goal| {
            let reach = self.reach(w, goal, square);
            // (not where it is now alone: where it goes, and what lies between)
            match crate::look::shown(&look).filter(|_| !rests && self.look.animate) {
                Some(now) => reach.and_from(self.reach(w, now, square)),
                None => reach,
            }
        });
        self.screens_where(|o, g| {
            let now = reach.as_ref().and_then(|r| r.on(g, fractional(o)));
            [now, drawn.on.on(o)].into_iter().flatten().any(|picture| picture || !rests)
        })
    }

    /// `output` is drawn with the window at `rect`; None: it is not drawn at all.
    pub(super) fn drew_window(&self, output: &Output, w: &Window, rect: Option<RectF>) {
        let square = square(w);
        let on = self.space.output_geometry(output).zip(rect).and_then(|(g, r)| self.reach(w, r, square).on(g, fractional(output)));
        let mut drawn = drawn(w).borrow_mut();
        drawn.square = square;
        drawn.on.drew(output, on);
    }

    /// Where an X11 menu or tooltip is drawn: all of its picture, from its X window's corner.
    fn overlay_picture(&self, x: &X11Surface) -> Rectangle<i32, Logical> {
        Rectangle::new(self.overlay_rect(x).loc, x.bbox().size)
    }

    /// The screens an X11 menu's or tooltip's commit can change: those it is on, and those whose last picture has it.
    fn overlay_screens(&self, x: &X11Surface) -> Vec<Output> {
        let (at, on) = (self.overlay_picture(x), overlay_on(x).borrow());
        self.screens_where(|o, g| at.overlaps(g) || on.on(o).is_some())
    }

    /// `output` is drawn, with this X11 menu or tooltip where it is now.
    pub(super) fn drew_overlay(&self, output: &Output, x: &X11Surface) {
        let on = self.space.output_geometry(output).is_some_and(|g| self.overlay_picture(x).overlaps(g));
        overlay_on(x).borrow_mut().drew(output, on.then_some(true));
    }

    /// The screens that a commit of the surface tree `root` can change, when it is a window's, a menu's or a tooltip's. None: it
    /// is not known, or the window switcher or the workspace chooser is open, which show every window.
    pub(super) fn screens_of(&self, root: &WlSurface) -> Option<Vec<Output>> {
        if self.switcher.is_some() || self.chooser.is_some() {
            return None;
        }
        if let Some(x) = self.overlays.iter().find(|x| x.wl_surface().as_ref() == Some(root)) {
            return Some(self.overlay_screens(x));
        }
        // a menu (xdg_popup, or a menu of one) belongs to a window or a panel
        let top = match self.popups.find_popup(root) {
            Some(menu) => smithay::desktop::find_popup_root_surface(&menu).ok()?,
            None => root.clone(),
        };
        if self.unplaced.contains(&top) {
            return None;
        }
        if let Some(w) = self.space.elements().find(|w| is_window_of(w, &top)) {
            return Some(self.window_screens(w));
        }
        if self.window_for(&top).is_some() {
            // minimized, or on a workspace that does not show
            return Some(vec![]);
        }
        // (a panel's menu is drawn on the panel's screen alone)
        let panel = |o: &&Output| layer_map_for_output(o).layer_for_surface(&top, WindowSurfaceType::TOPLEVEL).is_some();
        self.space.outputs().find(panel).map(|o| vec![o.clone()])
    }

    /// After a pass: while something moves, the screens it is on or goes to are drawn again, until it has settled. Never while the
    /// clock is stopped, nor where nobody sees it (behind the lock, on a dark screen): only a picture of it ends it, so that went on
    /// at every refresh until the screen showed it again, which draws it anew anyway.
    pub fn keep_moving(&self) {
        if !self.clock.running() || self.locked {
            return;
        }
        let mut screens: Vec<Output> = vec![];
        for w in self.space.elements().filter(|w| crate::look::animating(&look_of(w).borrow())) {
            screens.extend(self.window_screens(w));
        }
        // (a closing window's last picture is drawn on the screen it was taken from)
        let closing = |o: &&Output| self.closing.iter().any(|c| c.picture.as_ref().is_some_and(|(_, on)| *on == o.name()));
        screens.extend(self.space.outputs().filter(closing).cloned());
        screens.retain(|o| self.is_lit(o));
        if !screens.is_empty() {
            self.wake_outputs(&screens, false);
        }
    }
}

/// Whether a screen's scale is no whole number.
fn fractional(o: &Output) -> bool {
    o.current_scale().fractional_scale().fract() != 0.0
}

/// The screens an X11 menu or tooltip was last drawn on, kept with it.
fn overlay_on(x: &X11Surface) -> &RefCell<DrawnOn> {
    x.user_data().get_or_insert(RefCell::<DrawnOn>::default)
}
