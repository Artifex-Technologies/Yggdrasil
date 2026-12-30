//! What a surface shows and what that was drawn from. `State::dirty` only means "look again": each surface then works out the key
//! of the picture it would draw, and draws when that is not the key of the one it shows. Beside each painter stands the function
//! that puts what it draws from into the key (`dock_key` by `paint_dock`).
//!
//! The key is a hash of 128 bits over what the parts say of themselves with `Debug`. All of the model says that already, so a field
//! added to a part is in the key without a word here, a number is written out exactly, and nothing is copied. What is large or has
//! pictures in it is a [`Counted`].
//!
//! The net under it: in a debug build a picture that is not drawn again is drawn all the same, on the side, and has to come out as
//! the one on screen, byte for byte. A part missing from a key ends the panel there (`Shown::holds`), in every test that drives it.

use std::collections::hash_map::DefaultHasher;
use std::fmt::{self, Debug, Write};
use std::hash::Hasher;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(any(test, debug_assertions))]
use resvg::tiny_skia::Pixmap;

use crate::paint::Asked;

/// The next number of a count that never says the same twice (`Counted`, the fonts and the icons share it).
pub fn next() -> u64 {
    static COUNT: AtomicU64 = AtomicU64::new(1);
    COUNT.fetch_add(1, Ordering::Relaxed)
}

/// A part of the model that is too large for a key, or has pictures in it: in a key it stands with a number that is another one
/// after every change. Whoever changes it goes through `DerefMut`, and that is where it counts.
pub struct Counted<T> {
    part: T,
    at: u64,
}

impl<T> Counted<T> {
    /// To keep something beside it that a painter works out (how high a row is, where the list starts): not a change. A key is
    /// taken again after the drawing, and what a painter keeps comes out the same the next time.
    pub fn quiet(&mut self) -> &mut T {
        &mut self.part
    }
}

impl<T> From<T> for Counted<T> {
    fn from(part: T) -> Self {
        Counted { part, at: next() }
    }
}

impl<T: Default> Default for Counted<T> {
    fn default() -> Self {
        T::default().into()
    }
}

impl<T> Deref for Counted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.part
    }
}

impl<T> DerefMut for Counted<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.at = next();
        &mut self.part
    }
}

impl<T> Debug for Counted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.at)
    }
}

/// A key in the making.
pub struct Key([DefaultHasher; 2]);

impl Key {
    pub fn new() -> Key {
        let mut two = [DefaultHasher::new(), DefaultHasher::new()];
        // the two halves differ
        two[1].write_u8(1);
        Key(two)
    }

    pub fn add(&mut self, part: impl Debug) -> &mut Key {
        // (a hasher takes everything)
        let _ = write!(self, "{part:?}\u{1f}");
        self
    }

    pub fn done(&self) -> u128 {
        u128::from(self.0[0].finish()) << 64 | u128::from(self.0[1].finish())
    }
}

impl Write for Key {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.iter_mut().for_each(|h| h.write(s.as_bytes()));
        Ok(())
    }
}

/// The moment a look at the surfaces is for. It is read once, for all of them: the bar and the card that hangs from it show the same
/// one, and a painter never asks the clock itself.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub at: Instant,
    /// Seconds since 1970.
    pub secs: u64,
    /// The minute of the day.
    pub minute: u32,
}

impl Moment {
    pub fn now() -> Moment {
        Moment { at: Instant::now(), secs: crate::notify::now_secs(), minute: yggdrasil_conf::notifyrules::minute_now() }
    }
}

/// The picture a surface shows.
pub struct Shown {
    pub key: u128,
    /// What the painter asked about the pointer. Where it is, is not in the key: it moves all the time and most of its places look the
    /// same. The picture stays while it answers all of these the same.
    pub asked: Vec<Asked>,
    /// For the net: the picture, and what the painter gave back with it (where can be clicked), as a key.
    #[cfg(debug_assertions)]
    pub was: (Pixmap, u128),
}

impl Shown {
    /// Whether the picture of `key` with the pointer there is the one that is shown.
    pub fn is(&self, key: u128, pointer: (f32, f32)) -> bool {
        self.key == key && !self.other_lit(pointer)
    }

    /// Whether something else is lit with the pointer there.
    pub fn other_lit(&self, pointer: (f32, f32)) -> bool {
        self.asked.iter().any(|a| a.on(pointer) != a.answer)
    }

    /// The net: `now` is what would have been drawn, `gave` what the painter gave back with it. What is wrong with the key, if anything.
    #[cfg(debug_assertions)]
    pub fn holds(&self, name: &str, now: &Pixmap, gave: u128) -> Result<(), String> {
        let (was, gave_then) = &self.was;
        if (was.width(), was.height()) != (now.width(), now.height()) {
            return Err(format!("the {name} would have another size"));
        }
        if let Some(i) = was.pixels().iter().zip(now.pixels()).position(|(a, b)| a != b) {
            let (x, y) = (i as u32 % now.width(), i as u32 / now.width());
            let (a, b) = (was.pixels()[i], now.pixels()[i]);
            return Err(format!("the {name} was not drawn again and would be another picture, first at {x},{y}: {a:?}, now {b:?}"));
        }
        if *gave_then != gave {
            return Err(format!("the {name} was not drawn again and what can be clicked on it is something else"));
        }
        Ok(())
    }
}

/// So long a movement waits for the screen's word for its next picture. A covered surface hears from the screen once a second, one on a
/// dark screen may hear nothing: the movement goes on by the clock then, a few pictures of it, and ends when it should.
pub const LATE: Duration = Duration::from_millis(100);

/// What a surface shows, and its place in the frame clock: a surface that moves asks the compositor with each picture to say when the
/// screen is ready for the next one (`wl_surface.frame`), and until then what it would show waits. One that does not move asks for
/// nothing, so at rest nothing ticks.
#[derive(Default)]
pub struct Surface {
    pub shown: Option<Shown>,
    /// The compositor was asked and has not said it yet.
    asked: bool,
    /// When the last picture was put up while it was asked.
    since: Option<Instant>,
    /// It would be looked at by now, but for the picture on its way to the screen.
    held: bool,
    /// The screen is ready for its next picture, and there may be one.
    due: bool,
    /// The icons it was drawn without, for they were on their way (`Icons::missed`), and for its key another number each time one of
    /// them has come: a late icon in one card has no other surface drawn again.
    pub missed: Vec<(String, u32)>,
    pub icons: u64,
}

impl Surface {
    /// Whether what it shows next waits for the screen: only while it `moves`.
    pub fn waits(&mut self, moves: bool, now: Instant) -> bool {
        self.held = moves && self.asked && !self.is_late(now);
        self.due &= self.held;
        self.held
    }

    /// These icons have come. Whether it was drawn without one of them.
    pub fn icons_came(&mut self, came: &[(String, u32)]) -> bool {
        let lacked = self.missed.iter().any(|m| came.contains(m));
        if lacked {
            self.icons = next();
        }
        lacked
    }

    /// Something else is to be seen on it: it is looked at now, or when the picture on its way has arrived.
    pub fn wants(&mut self, now: Instant) {
        self.due |= !self.waits(true, now);
    }

    /// A picture was put up at `now`, or none was needed and the movement goes on. Whether the compositor is to be asked with it.
    pub fn asks(&mut self, now: Instant) -> bool {
        self.since = Some(now);
        !std::mem::replace(&mut self.asked, true)
    }

    /// The picture for `now` could not be put up (every buffer is still with the compositor): it is tried again later, not at once.
    pub fn put_off(&mut self, now: Instant) {
        self.since = Some(now);
    }

    /// The screen is ready. `steps`: the movement goes on by itself, whether or not anything waits.
    pub fn ready(&mut self, steps: bool) {
        self.asked = false;
        self.due |= self.held || steps;
    }

    /// Whether it is to be looked at now; that is told once.
    pub fn is_due(&mut self) -> bool {
        self.held &= !self.due;
        std::mem::take(&mut self.due)
    }

    pub fn has_due(&self) -> bool {
        self.due
    }

    fn is_late(&self, now: Instant) -> bool {
        self.since.is_none_or(|s| now >= s + LATE)
    }

    /// Until when the screen's word is waited for, while something waits for it.
    pub fn deadline(&self, steps: bool) -> Option<Instant> {
        (self.asked && !self.due && (self.held || steps)).then(|| self.since.map(|s| s + LATE)).flatten()
    }

    /// The deadline has passed: the word is not waited for (it may still come, and is not asked for twice).
    pub fn run_late(&mut self, steps: bool, now: Instant) {
        self.due |= self.deadline(steps).is_some_and(|d| now >= d);
    }

    /// When the next picture may be put up, for a movement that is not drawn at every one of the screen's.
    pub fn free_at(&self) -> Option<Instant> {
        self.since.filter(|_| self.asked).map(|s| s + LATE)
    }
}

/// Whether the net is there: in debug builds, unless a test that measures time puts it off.
#[cfg(debug_assertions)]
pub fn net() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("YGGDRASIL_PANEL_NET").is_none_or(|v| v != "off"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An icon that comes late has only what was drawn without it drawn again.
    #[test]
    fn a_late_icon_is_for_the_surfaces_that_lacked_it() {
        let icon = |name: &str| (name.to_string(), 22);
        let mut notch = Surface { missed: vec![icon("play"), icon("next")], ..Default::default() };
        let mut dock = Surface { missed: vec![icon("files")], ..Default::default() };
        let came = [icon("next"), icon("mail")];
        assert!(notch.icons_came(&came) && !dock.icons_came(&came));
        assert_eq!(dock.icons, 0);
        let first = notch.icons;
        assert!(notch.icons_came(&[icon("play")]) && notch.icons != first, "the next one makes another picture again");
    }

    #[test]
    fn a_key_tells_its_parts_apart() {
        let key = |parts: &[&str]| parts.iter().fold(Key::new(), |mut k, p| std::mem::replace(k.add(p), Key::new())).done();
        assert_eq!(key(&["a", "b"]), key(&["a", "b"]));
        assert_ne!(key(&["a", "b"]), key(&["ab", ""]));
        assert_ne!(key(&["a", "b"]), key(&["b", "a"]));
        let whole = Key::new().add(0.1f32).done();
        assert_ne!(whole >> 64, whole & u128::from(u64::MAX), "two halves, not one twice");
        assert_ne!(whole, Key::new().add(0.1f32 + f32::EPSILON).done(), "a number is written out exactly");
    }

    #[test]
    fn a_counted_part_is_another_one_after_every_change() {
        let key = |c: &Counted<Vec<u32>>| Key::new().add(c).done();
        let mut c: Counted<Vec<u32>> = vec![1, 2].into();
        let was = key(&c);
        assert_eq!((c.len(), key(&c)), (2, was), "looking at it changes nothing");
        c.quiet()[0] = 3;
        assert_eq!(key(&c), was);
        *c = vec![4];
        let then = key(&c);
        assert_ne!(then, was);
        c.push(1);
        assert_ne!(key(&c), then);
    }

    #[test]
    fn a_picture_stays_while_the_pointer_lights_the_same() {
        let pixmap = Pixmap::new(2, 2).unwrap();
        let ask = |p| crate::paint::asking(|| crate::paint::over(p, (10.0, 0.0, 10.0, 10.0))).1;
        let shown = Shown {
            key: 7,
            asked: ask((0.0, 0.0)),
            #[cfg(debug_assertions)]
            was: (pixmap.clone(), 0),
        };
        assert!(shown.is(7, (9.9, 0.0)) && !shown.is(8, (9.9, 0.0)));
        assert!(!shown.is(7, (10.0, 0.0)), "it is on it now");
        assert!(shown.is(7, (20.0, 0.0)), "and beside it again");
        let _ = pixmap;
    }

    /// YGG-730: a card that is drawn smaller asks about places in its own units.
    #[test]
    fn a_smaller_cards_places_are_the_surfaces() {
        let ask = |p| {
            crate::paint::asking(|| {
                let (_units, s, p) = crate::paint::in_units(0.5, 2.0, p);
                assert_eq!((s, p), (1.0, (12.0, 4.0)));
                crate::paint::over(p, (10.0, 0.0, 10.0, 10.0))
            })
        };
        let (on, asked) = ask((6.0, 2.0));
        assert!(on && asked == [crate::paint::Asked { rect: (5.0, 0.0, 5.0, 5.0), answer: true }], "{asked:?}");
        assert!(!asked[0].on((12.0, 2.0)));
        let whole = crate::paint::asking(|| crate::paint::over((12.0, 2.0), (10.0, 0.0, 10.0, 10.0))).1;
        assert_eq!(whole[0].rect, (10.0, 0.0, 10.0, 10.0), "and then the surface's own again");
    }

    #[test]
    fn a_movement_waits_for_the_screen_and_not_for_ever() {
        let (mut s, start) = (Surface::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!s.waits(true, at(0)), "the first picture goes up at once");
        assert!(s.asks(at(0)), "and asks for the next");
        assert!(s.waits(true, at(5)) && !s.has_due());
        s.ready(false);
        assert!(s.is_due() && !s.is_due(), "what waited is looked at once");
        assert!(s.asks(at(16)));
        s.ready(false);
        assert!(!s.has_due(), "nothing waited, nothing moves by itself: that was all");
        assert_eq!(s.deadline(false), None);
        // a slide goes on by itself
        assert!(s.asks(at(32)));
        s.ready(true);
        assert!(s.is_due());
        // the screen says nothing any more
        assert!(s.asks(at(48)));
        assert_eq!(s.deadline(true), Some(at(48) + LATE));
        s.run_late(true, at(100));
        assert!(!s.has_due());
        s.run_late(true, at(148));
        assert!(s.is_due());
        assert!(!s.asks(at(148)), "it was asked already");
        assert!(s.waits(true, at(149)), "the picture that went up by the clock counts too");
        assert!(!s.waits(true, at(248)), "and is not waited for either");
        assert!(s.waits(true, at(149)));
        assert!(!s.waits(false, at(149)), "the last picture of a movement waits for nothing");
        assert_eq!(s.deadline(false), None);
        // no buffer for it: tried again after the same time, not over and over
        s.run_late(true, at(300));
        assert!(s.is_due());
        s.put_off(at(300));
        assert_eq!(s.deadline(true), Some(at(300) + LATE));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn the_net_names_the_first_point_that_differs() {
        let (was, mut now) = (Pixmap::new(4, 3).unwrap(), Pixmap::new(4, 3).unwrap());
        let shown = Shown { key: 0, asked: vec![], was: (was, 5) };
        assert_eq!(shown.holds("dock", &now, 5), Ok(()));
        assert!(shown.holds("dock", &now, 6).unwrap_err().contains("clicked"));
        now.data_mut()[(2 * 4 + 1) * 4 + 3] = 255;
        assert!(shown.holds("dock", &now, 5).unwrap_err().contains("dock was not drawn again"));
        assert!(shown.holds("dock", &now, 5).unwrap_err().contains("at 1,2"));
        assert!(shown.holds("dock", &Pixmap::new(3, 4).unwrap(), 5).unwrap_err().contains("size"));
    }
}
