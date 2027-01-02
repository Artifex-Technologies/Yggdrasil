//! Yggdrasil's screen watch (yggdrasil-screenwatch): the compositor leaves a note while a screen's frame does not come back from
//! the graphics driver, and this program reads it. It looks, writes down and tells. It ends no program, no session and not the
//! computer: whether something is unsaved cannot be seen from outside. And it sends the compositor nothing that changes
//! something by itself: only the button of its notice has the frozen screen turned off and on.
//!
//! - `note`: the compositor's note.
//! - `watch`: what counts as a screen that stands still, and what follows when. It knows the world only through a trait, so the
//!   tests run it on a made-up one, in no time.
//! - `record`: what is written down, for `status` and for the next sign-in.
//! - `system`: the real world.

pub mod note;
pub mod record;
pub mod system;
pub mod watch;
