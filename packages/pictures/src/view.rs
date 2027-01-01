//! Where the picture is in the window: how large it is shown, turned which way, and which part of it is in the middle. All lengths are
//! pixels of the screen; a point of the picture is told in its own pixels, as it is stored (not turned).

use eframe::egui::{vec2, Pos2, Rect, Vec2};

/// The most that a picture is enlarged.
const MOST: f32 = 40.0;
/// The size goes by this much with a key or a button.
pub const STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// How large, as pixels of the screen for one of the picture. None: the whole picture, as large as the window has room for.
    size: Option<f32>,
    /// The point of the turned picture in the middle of the window, from its middle.
    middle: Vec2,
    /// Quarter turns to the right.
    pub turns: u8,
}

impl Default for View {
    fn default() -> View {
        View { size: None, middle: Vec2::ZERO, turns: 0 }
    }
}

impl View {
    /// The whole picture, turned to the right this many times.
    pub fn turned_by(turns: u8) -> View {
        View { turns, ..Default::default() }
    }

    /// The picture's size as it is turned.
    pub fn turned(&self, pic: Vec2) -> Vec2 {
        if self.turns % 2 == 1 {
            pic.yx()
        } else {
            pic
        }
    }

    /// The size with which PIC is whole in ROOM. A small one stays as small as it is.
    pub fn fit(&self, pic: Vec2, room: Vec2) -> f32 {
        let t = self.turned(pic);
        (room.x / t.x).min(room.y / t.y).clamp(1e-4, 1.0)
    }

    pub fn whole(&self) -> bool {
        self.size.is_none()
    }

    pub fn scale(&self, pic: Vec2, room: Vec2) -> f32 {
        self.size.unwrap_or_else(|| self.fit(pic, room))
    }

    /// Where the turned picture is in ROOM.
    pub fn place(&self, pic: Vec2, room: Rect) -> Rect {
        let k = self.scale(pic, room.size());
        Rect::from_center_size(room.center() - self.middle * k, self.turned(pic) * k)
    }

    /// The window shows no more emptiness than it has to: a picture that is larger covers it, a smaller one is in the middle.
    fn hold(&mut self, pic: Vec2, room: Vec2) {
        let k = self.scale(pic, room);
        let over = ((self.turned(pic) * k - room) / 2.0).max(Vec2::ZERO) / k;
        self.middle = self.middle.clamp(-over, over);
    }

    /// Shows it SCALE large; the point of the picture that is at AT stays there.
    pub fn to(&mut self, scale: f32, at: Pos2, pic: Vec2, room: Rect) {
        let was = self.scale(pic, room.size());
        let fit = self.fit(pic, room.size());
        let k = scale.clamp(fit.min(1.0), MOST);
        let from = at - room.center();
        self.middle += from / was - from / k;
        // (as small as the window: from now on it goes with the window again)
        self.size = (k > fit * 1.0001 || fit >= 1.0 && k != 1.0).then_some(k);
        self.hold(pic, room.size());
    }

    pub fn by(&mut self, factor: f32, at: Pos2, pic: Vec2, room: Rect) {
        self.to(self.scale(pic, room.size()) * factor, at, pic, room);
    }

    pub fn fit_again(&mut self) {
        (self.size, self.middle) = (None, Vec2::ZERO);
    }

    pub fn drag(&mut self, d: Vec2, pic: Vec2, room: Vec2) {
        self.middle -= d / self.scale(pic, room);
        self.hold(pic, room);
    }

    /// A quarter turn; the point in the middle stays there.
    pub fn turn(&mut self, right: bool) {
        let m = self.middle;
        (self.turns, self.middle) = if right { ((self.turns + 1) % 4, vec2(-m.y, m.x)) } else { ((self.turns + 3) % 4, vec2(m.y, -m.x)) };
    }

    /// Whether there is more of it than the window shows, so that it can be moved.
    pub fn moves(&self, pic: Vec2, room: Vec2) -> bool {
        let t = self.turned(pic) * self.scale(pic, room);
        t.x > room.x + 0.5 || t.y > room.y + 0.5
    }

    /// A point of the stored picture (0 to 1 each way) on the screen, when the turned picture is at PLACE.
    pub fn on_screen(&self, p: Vec2, place: Rect) -> Pos2 {
        let t = match self.turns {
            0 => p,
            1 => vec2(1.0 - p.y, p.x),
            2 => vec2(1.0 - p.x, 1.0 - p.y),
            _ => vec2(p.y, 1.0 - p.x),
        };
        place.min + t * place.size()
    }

    /// And back: the point of the stored picture at AT.
    pub fn in_picture(&self, at: Pos2, place: Rect) -> Vec2 {
        let t = (at - place.min) / place.size();
        match self.turns {
            0 => t,
            1 => vec2(t.y, 1.0 - t.x),
            2 => vec2(1.0 - t.x, 1.0 - t.y),
            _ => vec2(1.0 - t.y, t.x),
        }
    }
}

/// Which of the copies is drawn when the picture is SCALE large: the smallest that has a pixel for each of the screen's. WIDTHS: theirs,
/// the largest first; WIDE: the picture's.
pub fn level(widths: impl DoubleEndedIterator<Item = u32> + ExactSizeIterator, wide: u32, scale: f32) -> usize {
    let need = wide as f32 * scale;
    widths.enumerate().rev().find(|(_, w)| *w as f32 >= need * 0.999).map_or(0, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    const PIC: Vec2 = vec2(4000.0, 3000.0);
    fn room() -> Rect {
        Rect::from_min_size(pos2(10.0, 50.0), vec2(1000.0, 800.0))
    }

    #[test]
    fn whole_at_first_and_small_ones_stay_small() {
        let v = View::default();
        assert_eq!(v.place(PIC, room()), Rect::from_center_size(room().center(), vec2(1000.0, 750.0)));
        assert_eq!(v.place(vec2(100.0, 40.0), room()).size(), vec2(100.0, 40.0));
        assert!(!v.moves(PIC, room().size()));
    }

    #[test]
    fn what_is_under_the_pointer_stays_there() {
        for turns in 0..4 {
            let mut v = View { turns, ..Default::default() };
            let at = pos2(400.0, 300.0);
            let was = v.in_picture(at, v.place(PIC, room()));
            v.by(3.0, at, PIC, room());
            v.by(1.7, at, PIC, room());
            let now = v.in_picture(at, v.place(PIC, room()));
            assert!((was - now).length() < 1e-3, "{turns}: {was} {now}");
            let back = v.on_screen(now, v.place(PIC, room()));
            assert!(back.distance(at) < 0.1);
            // all the way back it is whole again, in the middle
            v.by(0.01, at, PIC, room());
            assert!(v.whole() && v.place(PIC, room()).center() == room().center());
        }
    }

    #[test]
    fn it_cannot_be_moved_out_of_the_window() {
        let mut v = View::default();
        v.to(1.0, room().center(), PIC, room());
        assert!(v.moves(PIC, room().size()));
        v.drag(vec2(90_000.0, 90_000.0), PIC, room().size());
        assert!((v.place(PIC, room()).min - room().min).length() < 0.01);
        v.drag(vec2(-90_000.0, 0.0), PIC, room().size());
        assert!((v.place(PIC, room()).right_top() - room().right_top()).length() < 0.01);
        // one that is as high as the window goes sideways alone
        let wide = vec2(3000.0, 100.0);
        let mut v = View::default();
        v.to(1.0, room().center(), wide, room());
        v.drag(vec2(50.0, 50.0), wide, room().size());
        assert_eq!(v.place(wide, room()).center(), room().center() + vec2(50.0, 0.0));
    }

    #[test]
    fn four_turns_are_none() {
        let mut v = View::default();
        v.to(1.0, pos2(200.0, 200.0), PIC, room());
        let was = v;
        let middle = |v: &View| v.in_picture(room().center(), v.place(PIC, room()));
        for right in [true, false] {
            for _ in 0..4 {
                v.turn(right);
                assert!((middle(&v) - middle(&was)).length() < 1e-3);
            }
            assert_eq!(v, was);
        }
        v.turn(true);
        assert_eq!(v.turned(PIC), vec2(3000.0, 4000.0));
        // turned to the right, what was on the left is above
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 40.0));
        assert_eq!(v.on_screen(vec2(0.0, 0.5), place), pos2(15.0, 0.0));
    }

    #[test]
    fn the_copy_with_enough_pixels() {
        let l = |scale| level([4000u32, 2000, 1000, 500].into_iter(), 4000, scale);
        assert_eq!([l(3.0), l(1.0), l(0.6), l(0.5), l(0.3), l(0.25), l(0.01)], [0, 0, 0, 1, 1, 2, 3]);
    }
}
