//! The virtual screens on the hardware backend (`virtual-output` on the control socket, outputs.rs): screens without a monitor
//! that a program streams, as Sunshine does to a tablet. No CRTC shows them, so nothing flips: each has a vblank grid of its own
//! at its mode's rate, and a pass over one works out what changed on it without drawing it. Its copies are drawn when they are
//! asked for, like every screen's (readback.rs), so a virtual screen nobody streams costs no drawing.
//!
//! A pass is made only after something changed on it, then not again before its next vblank; that vblank sends the frame
//! callbacks of the surfaces it times, so the programs on it draw at its rate. Nothing runs while nothing changes.

use std::sync::Arc;
use std::time::Instant;

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode, Output};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as FeedbackKind;

use crate::pointer::Picture;
use crate::state::{App, Draw, ShownFifo};

pub struct Screen {
    pub output: Output,
    /// something changed since the last pass
    pub dirty: bool,
    /// the vblank after the last pass: until then no other, and its callbacks go out there
    pub next: Option<Instant>,
    /// what is known to be on it, and the size and scale that is for
    damage: OutputDamageTracker,
    seen_at: Option<(Mode, f64)>,
    /// whether it was dark and locked, and the pointer on it, in the last pass
    look: (bool, bool),
    pointer: Option<(Arc<Picture>, (i32, i32))>,
    epoch: Instant,
    flips: u64,
    changed: bool,
    feedback: Vec<OutputPresentationFeedback>,
    fifo: ShownFifo,
}

impl Screen {
    fn new(output: Output) -> Screen {
        Screen {
            damage: OutputDamageTracker::from_output(&output),
            output,
            dirty: true,
            next: None,
            seen_at: None,
            look: (false, false),
            pointer: None,
            epoch: Instant::now(),
            flips: 0,
            changed: false,
            feedback: vec![],
            fifo: vec![],
        }
    }

    /// What is on it now, against the last pass: whether anything changed. The surfaces on it are timed by it from here on.
    pub fn look_at<R: Draw>(&mut self, renderer: &mut R, app: &mut App, dark: bool) -> bool
    where
        R::TextureId: Send + Clone + 'static,
    {
        self.dirty = false;
        let o = self.output.clone();
        let at = o.current_mode().map(|m| (m, o.current_scale().fractional_scale()));
        let look = (dark, app.locked);
        let anew = at != self.seen_at || look != self.look;
        if anew {
            self.damage = OutputDamageTracker::from_output(&o);
            (self.seen_at, self.look) = (at, look);
        }
        // the pointer is not among the elements: it goes on top of the copies
        let pointer = if dark { None } else { app.pointer_picture(&o) };
        let same = match (&pointer, &self.pointer) {
            (Some((a, p)), Some((b, q))) => p == q && (Arc::ptr_eq(a, b) || **a == **b),
            (None, None) => true,
            _ => false,
        };
        self.pointer = pointer;
        let (elements, _) = crate::readback::screen_elements(app, renderer, &o, dark);
        let damaged = match self.damage.damage_output(usize::from(!anew), &elements) {
            Ok((damage, states)) => {
                let damaged = damage.is_some_and(|d| !d.is_empty());
                // which screen times each surface, then the presentation feedback that goes by it
                app.update_primary_scanout(&o, &states);
                self.feedback.push(app.take_feedback(&o, &states));
                damaged
            }
            // (a screen without a mode: never a virtual one)
            Err(_) => false,
        };
        self.changed = anew || damaged || !same;
        let now = Instant::now();
        let period = crate::pacing::period_of(at.map_or(60_000, |(m, _)| m.refresh));
        self.next = Some(crate::pacing::next_vblank(Some(self.epoch), period, now, false));
        self.changed
    }
}

/// The list as the App has it: a screen for every virtual one that is on, none for those that went.
pub fn sync(screens: &mut Vec<Screen>, app: &App) {
    let on = |o: &Output| app.is_virtual(&o.name()) && app.space.outputs().any(|x| x == o);
    screens.retain(|s| on(&s.output));
    for o in app.space.outputs() {
        if app.is_virtual(&o.name()) && !screens.iter().any(|s| s.output == *o) {
            screens.push(Screen::new(o.clone()));
        }
    }
}

/// What a vblank that has come owes the programs.
pub struct Due {
    output: Output,
    changed: bool,
    seq: u64,
    feedback: Vec<OutputPresentationFeedback>,
    fifo: ShownFifo,
}

/// The screens whose vblank has come by `now`: they may be looked at again.
pub fn due(screens: &mut [Screen], now: Instant) -> Vec<Due> {
    let come = screens.iter_mut().filter(|s| s.next.is_some_and(|t| t <= now));
    come.map(|s| {
        s.next = None;
        s.flips += u64::from(s.changed);
        Due {
            output: s.output.clone(),
            changed: std::mem::take(&mut s.changed),
            seq: s.flips,
            feedback: std::mem::take(&mut s.feedback),
            fifo: std::mem::take(&mut s.fifo),
        }
    })
    .collect()
}

/// The vblank: the frame callbacks go out, and the feedback and the fifo updates of the pass before it are answered.
pub fn tell(app: &mut App, d: Due) {
    let t = app.mono_now();
    if d.changed {
        crate::timing::flipped(&d.output, t, d.seq, false);
        let refresh = crate::timing::refresh_kind(false, crate::timing::period(&d.output));
        crate::timing::present(d.feedback, t, refresh, d.seq, FeedbackKind::empty());
    } else {
        crate::timing::present_held(&d.output, d.feedback, t, FeedbackKind::empty());
    }
    app.latch(d.fifo);
    app.send_frames_on(&d.output, t);
}

/// After a pass (with the backend let go for `changed` ones): the fifo updates it showed are latched now, or at its vblank.
pub fn settle(s: &mut Screen, app: &mut App) {
    if s.changed {
        app.latched(&s.output);
    } else {
        s.fifo = app.showing_fifo(&s.output);
    }
}
