//! The lock and login screens' own on-screen keyboard (YGG-32). They draw their own password field, which a separate keyboard
//! program (wvkbd, on a layer the lock covers) cannot type into, so they draw one themselves: digits, letters, Shift (the next
//! letter in capitals), a page of symbols, Backspace, Space and Enter. It is shown by a button beside the field (the keyboard
//! sign), and on the lock screen at once when the screen locks in tablet mode with no keyboard plugged in (the tablet watcher
//! says so, laptop::tablet). Pointer clicks and finger taps press its keys.
//!
//! What it must never do: show which key was pressed. No key lights up, nothing grows or pops up under the finger, and a
//! screen reader gets the keys as buttons with their names, never what was typed (a11y.rs).

use crate::draw::{self, fill_rounded, stroke_rounded, Fonts, Rgba};
use crate::readable::{self, LARGE};
use crate::state::Key;
use tiny_skia::Pixmap;

/// What a key on the keyboard does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    /// Types this character (a letter in capitals while Shift is on).
    Char(char),
    Shift,
    /// To the page of symbols, or back to the letters.
    Page,
    Space,
    Backspace,
    Enter,
}

/// The rows of the letters page and of the symbols page. Every printable ASCII character is on one of them (a test checks).
const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"];
const SYMBOLS: [&str; 4] = ["[]{}<>~`|\\", "!@#$%^&*()", "-_=+;:'\"/", ",.?"];

/// The keyboard's own state: shown or not, which page, Shift.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keyboard {
    pub shown: bool,
    pub symbols: bool,
    pub shift: bool,
}

/// A key and where it is drawn (x, y, w, h), in the picture's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub cap: Cap,
    pub rect: (f32, f32, f32, f32),
}

impl Keyboard {
    /// The rows of keys of the page shown, each key with its width in key units (a row is at most 10 units wide); None is an
    /// empty place.
    pub fn rows(&self) -> Vec<Vec<(Option<Cap>, f32)>> {
        let page = if self.symbols { SYMBOLS } else { LETTERS };
        let chars = |s: &str| s.chars().map(|c| (Some(Cap::Char(c)), 1.0)).collect::<Vec<_>>();
        // Shift is for letters; on the symbols page its place stays empty
        let mut third = vec![(if self.symbols { None } else { Some(Cap::Shift) }, 1.5)];
        third.extend(chars(page[3]));
        let used: f32 = third.iter().map(|k| k.1).sum::<f32>() + 1.5;
        if used < 10.0 {
            third.push((None, 10.0 - used));
        }
        third.push((Some(Cap::Backspace), 1.5));
        let bottom = vec![(Some(Cap::Page), 2.0), (Some(Cap::Space), 5.5), (Some(Cap::Enter), 2.5)];
        vec![chars(page[0]), chars(page[1]), chars(page[2]), third, bottom]
    }

    /// What pressing `cap` types (None: it changed the keyboard itself, or nothing). Shift holds for one letter.
    pub fn press(&mut self, cap: Cap) -> Option<Key> {
        match cap {
            Cap::Char(c) => {
                let shifted = self.shift && c.is_ascii_lowercase();
                if c.is_ascii_alphabetic() {
                    self.shift = false;
                }
                Some(Key::Char(if shifted { c.to_ascii_uppercase() } else { c }))
            }
            Cap::Shift => {
                self.shift = !self.shift;
                None
            }
            Cap::Page => {
                self.symbols = !self.symbols;
                self.shift = false;
                None
            }
            Cap::Space => Some(Key::Char(' ')),
            Cap::Backspace => Some(Key::Backspace),
            Cap::Enter => Some(Key::Enter),
        }
    }

    /// The keyboard goes (and starts on the letters next time).
    pub fn hide(&mut self) {
        *self = Keyboard::default();
    }

    /// The keys' places in a picture `w` x `h`, at the text size `k` (1 normal): a block at the bottom, centred, as wide as the
    /// picture up to 72 key widths' worth of room, the keys `KEY_H * k` high (less when that would take more than 45 % of the
    /// picture's height). Gaps (an empty place) are left out.
    pub fn layout(&self, w: f32, h: f32, k: f32) -> Vec<Placed> {
        let (width, unit_h, gap, pad) = self.geometry(w, h, k);
        let left = (w - width) / 2.0;
        let unit = (width - 2.0 * pad) / 10.0;
        let rows = self.rows();
        let top = h - (rows.len() as f32 * unit_h + 2.0 * pad);
        let mut out = vec![];
        for (r, row) in rows.iter().enumerate() {
            let row_w: f32 = row.iter().map(|k| k.1).sum();
            let mut x = left + pad + (10.0 - row_w) / 2.0 * unit;
            let y = top + pad + r as f32 * unit_h;
            for &(cap, units) in row {
                if let Some(cap) = cap {
                    out.push(Placed { cap, rect: (x + gap / 2.0, y + gap / 2.0, units * unit - gap, unit_h - gap) });
                }
                x += units * unit;
            }
        }
        out
    }

    /// The keyboard's block: its width, a row's height, the gap between keys and the room around them.
    fn geometry(&self, w: f32, h: f32, k: f32) -> (f32, f32, f32, f32) {
        let k = k.clamp(1.0, 2.5);
        let rows = 5.0;
        let pad = 10.0 * k.min(1.5);
        let unit_h = (KEY_H * k).min((h * 0.45 - 2.0 * pad) / rows).max(20.0);
        let width = w.min(unit_h * 15.0 + 2.0 * pad);
        (width, unit_h, (unit_h * 0.14).max(3.0), pad)
    }

    /// The keyboard's whole block (x, y, w, h) in a picture `w` x `h`: what the sign-in moves up out of the way of.
    pub fn area(&self, w: f32, h: f32, k: f32) -> (f32, f32, f32, f32) {
        let (width, unit_h, _, pad) = self.geometry(w, h, k);
        let bh = 5.0 * unit_h + 2.0 * pad;
        ((w - width) / 2.0, h - bh, width, bh)
    }

    /// The key at (x, y), if any.
    pub fn hit(&self, keys: &[Placed], x: f32, y: f32) -> Option<Cap> {
        keys.iter().find(|p| x >= p.rect.0 && x < p.rect.0 + p.rect.2 && y >= p.rect.1 && y < p.rect.1 + p.rect.3).map(|p| p.cap)
    }

    /// A key's name for a screen reader (and its label when it has no character of its own): "q", "Q" with Shift, "Shift",
    /// "Symbols" or "Letters", "Space", "Backspace", "Enter".
    pub fn name(&self, cap: Cap) -> String {
        match cap {
            Cap::Char(c) if self.shift && c.is_ascii_lowercase() => c.to_ascii_uppercase().to_string(),
            Cap::Char(c) => match c {
                ' ' => "Space".into(),
                c => c.to_string(),
            },
            Cap::Shift => if self.shift { "Shift (on)" } else { "Shift" }.into(),
            Cap::Page => if self.symbols { "Letters" } else { "Symbols" }.into(),
            Cap::Space => "Space".into(),
            Cap::Backspace => "Backspace".into(),
            Cap::Enter => "Enter".into(),
        }
    }

    /// What is drawn on a key.
    pub fn label(&self, cap: Cap) -> String {
        match cap {
            // words, not signs: the system's reading fonts need not have arrows
            Cap::Shift => "Shift".into(),
            Cap::Page => if self.symbols { "ABC" } else { "?123" }.into(),
            Cap::Space => String::new(),
            c => self.name(c),
        }
    }
}

/// A row's height at the normal text size.
pub const KEY_H: f32 = 52.0;

/// The keyboard's colours: the design's own, or high contrast's (black keys outlined in white, white letters).
pub struct Colours {
    pub high_contrast: bool,
    pub accent: Rgba,
    pub on_accent: Rgba,
    /// What the keys lie on.
    pub block: Rgba,
    /// The button beside the field while no keyboard shows: its ground and its sign.
    pub button: (Rgba, Rgba),
}

/// Draws the keyboard at the bottom of `pix`: a dark block, the keys on it. Nothing marks a pressed key.
pub fn draw(pix: &mut Pixmap, fonts: &Fonts, kb: &Keyboard, keys: &[Placed], k: f32, c: &Colours) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (ax, ay, aw, ah) = kb.area(w, h, k);
    let hc = c.high_contrast;
    fill_rounded(pix, ax, ay, aw, ah + 16.0, 14.0, c.block);
    if hc {
        stroke_rounded(pix, (ax + 1.0, ay + 1.0, aw - 2.0, ah + 14.0), 14.0, 2.0, (255, 255, 255, 255));
    }
    for p in keys {
        let (x, y, kw, kh) = p.rect;
        let strong = matches!(p.cap, Cap::Enter) || (p.cap == Cap::Shift && kb.shift);
        let fill = match (hc, strong) {
            (_, true) => c.accent,
            (true, false) => (0, 0, 0, 255),
            (false, false) => (255, 255, 255, 34),
        };
        fill_rounded(pix, x, y, kw, kh, kh * 0.18, fill);
        if hc && !strong {
            stroke_rounded(pix, (x + 1.0, y + 1.0, kw - 2.0, kh - 2.0), kh * 0.18, 2.0, (255, 255, 255, 255));
        }
        let text = if strong { c.on_accent } else { (255, 255, 255, 255) };
        let label = kb.label(p.cap);
        let size = kh * if label.chars().count() > 1 { 0.34 } else { 0.46 };
        let font = &fonts.regular;
        // (on a narrow screen "Backspace" is wider than its key)
        let size = size * ((kw - 2.0) / draw::text_width(font, size, &label).max(1.0)).min(1.0);
        let tw = draw::text_width(font, size, &label);
        draw::draw_text(pix, font, size, x + (kw - tw) / 2.0, y + kh / 2.0, text, &label);
        if p.cap == Cap::Space {
            fill_rounded(pix, x + kw * 0.3, y + kh * 0.62, kw * 0.4, 3.0, 1.5, text);
        }
    }
}

/// The button beside the password field that shows or hides the keyboard: where it goes for a field at `field`, in a picture
/// `w` wide (right of the field, or under its right end when there is no room).
pub fn button_rect(field: (f32, f32, f32, f32), w: f32, k: f32) -> (f32, f32, f32, f32) {
    let (fx, fy, fw, fh) = field;
    let size = (40.0 * k.clamp(1.0, 2.5)).min(fh.max(28.0));
    let gap = 8.0 * k.clamp(1.0, 2.5);
    if fx + fw + gap + size <= w {
        (fx + fw + gap, fy + (fh - size) / 2.0, size, size)
    } else {
        (fx + fw - size, fy + fh + gap, size, size)
    }
}

/// The button: a keyboard sign (keys in three rows and a space bar) on a round button, in the accent while the keyboard shows.
pub fn draw_button(pix: &mut Pixmap, r: (f32, f32, f32, f32), on: bool, c: &Colours) {
    let (x, y, s, _) = r;
    let hc = c.high_contrast;
    let (fill, ink) = match (on, hc) {
        (true, _) => (c.accent, c.on_accent),
        (false, _) => c.button,
    };
    if !on && !hc {
        fill_rounded(pix, x, y, s, s, s / 2.0, (0, 0, 0, readable::shade_for(pix, r, ink, fill.3, LARGE)));
    }
    fill_rounded(pix, x, y, s, s, s / 2.0, fill);
    if hc && !on {
        stroke_rounded(pix, (x + 1.0, y + 1.0, s - 2.0, s - 2.0), s / 2.0, 2.0, (255, 255, 255, 255));
    }
    // the sign: an outline 0.56 of the button wide, three rows of small keys and a bar
    let (bw, bh) = (s * 0.56, s * 0.38);
    let (bx, by) = (x + (s - bw) / 2.0, y + (s - bh) / 2.0);
    stroke_rounded(pix, (bx, by, bw, bh), bh * 0.18, (s * 0.04).max(1.2), ink);
    let dot = bw / 11.0;
    for row in 0..2 {
        for i in 0..5 {
            let dx = bx + dot * (1.0 + 2.0 * i as f32);
            fill_rounded(pix, dx, by + bh * (0.2 + 0.25 * row as f32), dot, dot, dot * 0.3, ink);
        }
    }
    fill_rounded(pix, bx + bw * 0.25, by + bh * 0.72, bw * 0.5, dot * 0.9, dot * 0.3, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(kb: &mut Keyboard, caps: &[Cap]) -> String {
        caps.iter().filter_map(|&c| kb.press(c)).map(|k| if let Key::Char(c) = k { c } else { '#' }).collect()
    }

    #[test]
    fn every_printable_character_is_on_a_page() {
        for c in (0x20u8..0x7f).map(char::from) {
            let on = |page: [&str; 4]| page.iter().any(|r| r.contains(c.to_ascii_lowercase()));
            assert!(c == ' ' || on(LETTERS) || on(SYMBOLS), "{c:?} has no key");
        }
        // and no row is wider than the keyboard
        for kb in [Keyboard::default(), Keyboard { symbols: true, ..Default::default() }] {
            for row in kb.rows() {
                assert!(row.iter().map(|k| k.1).sum::<f32>() <= 10.01, "{row:?}");
            }
        }
    }

    #[test]
    fn shift_is_for_one_letter_and_the_symbols_page_comes_and_goes() {
        let mut kb = Keyboard { shown: true, ..Default::default() };
        assert_eq!(typed(&mut kb, &[Cap::Shift, Cap::Char('a'), Cap::Char('b')]), "Ab", "Shift holds for one letter");
        assert!(!kb.shift);
        assert_eq!(typed(&mut kb, &[Cap::Shift, Cap::Char('1'), Cap::Char('c')]), "1C", "a digit leaves Shift on for the letter");
        assert_eq!(typed(&mut kb, &[Cap::Shift, Cap::Shift, Cap::Char('d')]), "d", "Shift twice: off again");
        assert_eq!(typed(&mut kb, &[Cap::Page, Cap::Char('!'), Cap::Page, Cap::Char('e')]), "!e");
        assert!(!kb.symbols);
        kb.shift = true;
        kb.press(Cap::Page);
        assert!(kb.symbols && !kb.shift, "the symbols page has no Shift");
        assert!(kb.rows()[3].iter().all(|k| k.0 != Some(Cap::Shift)));
        assert_eq!(kb.press(Cap::Space), Some(Key::Char(' ')));
        assert_eq!(kb.press(Cap::Backspace), Some(Key::Backspace));
        assert_eq!(kb.press(Cap::Enter), Some(Key::Enter));
        kb.hide();
        assert_eq!(kb, Keyboard::default(), "hidden, and back on the letters next time");
    }

    #[test]
    fn the_keys_are_laid_out_at_the_bottom_and_hit_where_they_are_drawn() {
        let kb = Keyboard { shown: true, ..Default::default() };
        let keys = kb.layout(1280.0, 720.0, 1.0);
        assert_eq!(keys.len(), 10 + 10 + 9 + 9 + 3);
        let (ax, ay, aw, ah) = kb.area(1280.0, 720.0, 1.0);
        assert!((ay + ah - 720.0).abs() < 0.01 && ah <= 720.0 * 0.45 + 0.01, "at the bottom, at most 45 % high");
        for p in &keys {
            let (x, y, w, h) = p.rect;
            assert!(x >= ax && x + w <= ax + aw + 0.01 && y >= ay && y + h <= ay + ah + 0.01, "{p:?} inside the block");
            assert_eq!(kb.hit(&keys, x + w / 2.0, y + h / 2.0), Some(p.cap), "its middle hits it");
            for q in &keys {
                let apart = x + w <= q.rect.0 || q.rect.0 + q.rect.2 <= x || y + h <= q.rect.1 || q.rect.1 + q.rect.3 <= y;
                assert!(p == q || apart, "{p:?} and {q:?} overlap");
            }
        }
        assert_eq!(kb.hit(&keys, 5.0, 5.0), None);
        // 'q' starts the second row, under '1'; Enter is the last key
        let at = |c: Cap| keys.iter().find(|p| p.cap == c).unwrap().rect;
        assert!((at(Cap::Char('q')).0 - at(Cap::Char('1')).0).abs() < 0.01);
        assert_eq!(keys.last().unwrap().cap, Cap::Enter);
        // bigger text: taller keys, still at most 45 % of a small screen
        let big = kb.layout(1280.0, 720.0, 1.5);
        assert!(big[0].rect.3 > keys[0].rect.3);
        let small = kb.area(800.0, 480.0, 2.5);
        assert!(small.3 <= 480.0 * 0.45 + 0.01 && small.2 <= 800.0);
    }

    #[test]
    fn the_names_say_the_key_never_anything_typed() {
        let mut kb = Keyboard::default();
        assert_eq!(kb.name(Cap::Char('q')), "q");
        assert_eq!(kb.name(Cap::Page), "Symbols");
        kb.shift = true;
        assert_eq!(kb.name(Cap::Char('q')), "Q");
        assert_eq!(kb.name(Cap::Shift), "Shift (on)");
        assert_eq!(kb.name(Cap::Char('1')), "1");
        kb.symbols = true;
        assert_eq!(kb.name(Cap::Page), "Letters");
    }

    #[test]
    fn the_button_sits_beside_the_field_or_under_it() {
        assert_eq!(button_rect((100.0, 200.0, 300.0, 54.0), 1280.0, 1.0), (408.0, 207.0, 40.0, 40.0));
        let r = button_rect((900.0, 200.0, 370.0, 54.0), 1280.0, 1.0);
        assert!(r.0 + r.2 <= 1280.0 && r.1 > 254.0, "no room on the right: under the field's right end {r:?}");
    }
}
