//! yggdrasil-daylight: wallpapers that go through the day. A day file (NAME.day) is one drawing that is lit twelve times: it holds
//! for each point the number of a colour that has a value in each of twelve lights, the group of lamps that shines there, and how
//! much open sky there is. For a time and a place the two nearest lights are mixed, the lamps that burn at that hour are laid over
//! them, and sun and moon go behind the hills, the moon in its real phase.
//!
//!   let day = Day::open(path)?;
//!   let (place, _) = place::find(&place::Files::system(), hours);
//!   let mut shown = None;                                                  // one for each screen
//!   let new = day.frame(now, place, hours, &view, &mut buffer, &mut shown)?;   // false: nothing has changed, nothing is drawn
//!   let again = day.next(now, place, hours);                               // when to come back
//!
//! or, for a picture that stays at one hour, `day.paint(&day.still(Phase::Sunset), &view, &mut buffer)`. For a wallpaper there are
//! `Day::beside`, `Moment::now` and `Day::cover`: the day file beside its picture, this computer's time and place, and a screen of
//! any size. The library asks no network and starts no thread, and but for `Moment::now` whoever calls it says what time it is.
//! README.md has the file's format.

mod file;
mod picture;
pub mod place;
mod screen;
pub mod sky;

pub use file::Day;
pub use picture::{Look, Phase, View};
pub use screen::Moment;
