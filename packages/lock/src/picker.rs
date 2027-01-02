//! The login screen's drop-downs for a finger (YGG-92): the session (the list F2 goes through) and, with several accounts, the
//! account (the list Down and Up go through). Each is a box with the chosen one's name and a small arrow, drawn as the power
//! buttons are (their height, text size, margin and look, high contrast included), top left on the main display, where no
//! design puts its field, its keyboard button or the power buttons. A tap on a box opens its list under it; a tap on a name
//! picks it, anywhere else closes the list. The list stops above the power buttons' row (a long one goes on in a column
//! beside it) and the boxes are placed in the room above the on-screen keyboard while it shows, so neither ever covers them.
//!
//! They show from the first touch on (greeter.rs): the login screen cannot tell a 2-in-1 folded into a tablet from one with its
//! keyboard (the tablet watcher runs in a signed-in session, and the greeter is a Wayland client of cage, which reads no
//! switches), so a finger on the screen is what says one is used without keys. With a mouse or keys only F2 and the hint
//! line, as before.

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::design::{self, Design, Look, POWER_GAP, POWER_H, POWER_MARGIN, POWER_TEXT};
use crate::draw::{self, fill_rounded, stroke_rounded, Fonts, Rgba};

/// (x, y, w, h) in the sign-in's pixels.
pub type Rect = (f32, f32, f32, f32);

/// Which drop-down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Session,
    Account,
}

/// A drop-down as it is drawn: what it chooses, the names in its list and the chosen one.
pub struct Picker<'a> {
    pub kind: Pick,
    pub items: &'a [String],
    pub chosen: usize,
}

impl Picker<'_> {
    /// What the box says for item `i`: "Yggdrasil session", or how the account is shown.
    fn label(&self, i: usize) -> String {
        let name = self.items.get(i).map(String::as_str).unwrap_or("");
        match self.kind {
            Pick::Session => format!("{name} session"),
            Pick::Account => name.to_string(),
        }
    }

    /// What the closed box shows for item `i` in a sign-in `w` wide.
    pub fn in_box(&self, i: usize, fonts: &Fonts, w: f32, k: f32) -> String {
        short(fonts, &self.label(i), w, k)
    }

    /// What its row in the open list shows.
    fn in_row(&self, i: usize, fonts: &Fonts, w: f32, k: f32) -> String {
        short(fonts, self.items.get(i).map_or("", String::as_str), w, k)
    }
}

/// `name` no longer than `LONGEST`, or than the sign-in's width `w` allows.
fn short(fonts: &Fonts, name: &str, w: f32, k: f32) -> String {
    let room = (LONGEST * POWER_TEXT * k).min(w - (2.0 * (POWER_MARGIN + PAD) + ARROW) * k);
    cut(&fonts.bold, POWER_TEXT * k, name, room)
}

/// `text`, or as much of its beginning as takes no more than `room` with an ellipsis after it. What stands in brackets at its end stays
/// if there is room for it: the account's name, where two people have the same one (names.rs).
fn cut(font: &ab_glyph::FontVec, size: f32, text: &str, room: f32) -> String {
    let fits = |s: &String| draw::text_width(font, size, s) <= room;
    let end = text.rfind(" (").filter(|_| text.ends_with(')')).unwrap_or(text.len());
    let shorter = |text: &str, end: &str| -> Option<String> {
        let starts = text.char_indices().rev().map(|(i, _)| text[..i].trim_end()).filter(|start| end.is_empty() || !start.is_empty());
        starts.map(|start| format!("{start}…{end}")).find(fits)
    };
    let whole = Some(text.to_string()).filter(fits);
    whole.or_else(|| shorter(&text[..end], &text[end..])).or_else(|| shorter(text, "")).unwrap_or_else(|| "…".into())
}

/// Where the drop-downs were drawn: what a tap hits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    /// Each drop-down's box, in the order given.
    pub boxes: Vec<(Pick, Rect)>,
    /// The open list's rows: the item's place in its list, and where it is.
    pub rows: Vec<(usize, Rect)>,
}

impl Hits {
    /// The box at (x, y).
    pub fn box_at(&self, x: f32, y: f32) -> Option<Pick> {
        self.boxes.iter().find(|(_, r)| inside(*r, x, y)).map(|b| b.0)
    }

    /// The open list's item at (x, y).
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().find(|(_, r)| inside(*r, x, y)).map(|r| r.0)
    }
}

pub fn inside((rx, ry, rw, rh): Rect, x: f32, y: f32) -> bool {
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

/// The room the arrow takes at a box's right end.
const ARROW: f32 = 22.0;
/// The room before the text in a box or a row.
const PAD: f32 = 18.0;
/// The longest name that is shown whole, in text sizes: about 36 letters.
const LONGEST: f32 = 20.0;
/// How much of the width the boxes may take in one row: the designs need the rest for the person's name.
const ROW: f32 = 0.7;
/// How much of what an open list stands on hides the design.
const LIST: u8 = 242;

/// Where the drop-downs go in a sign-in `w` wide whose design was drawn `h` high (above the on-screen keyboard while it shows),
/// `k` times the power buttons' size: the boxes in a row from the top left corner (the next one under the first when the row
/// is full), and while `open` names one of them, its list under the boxes, never down to the power buttons' row.
pub fn layout(fonts: &Fonts, w: f32, h: f32, pickers: &[Picker], open: Option<Pick>, k: f32) -> Hits {
    let (m, bh, gap) = (POWER_MARGIN * k, (POWER_H * k).round(), POWER_GAP * k);
    let size = POWER_TEXT * k;
    let widest = |p: &Picker, label: bool| {
        (0..p.items.len())
            .map(|i| if label { p.in_box(i, fonts, w, k) } else { p.in_row(i, fonts, w, k) })
            .map(|name| draw::text_width(&fonts.bold, size, &name))
            .fold(0.0f32, f32::max)
    };
    let mut hits = Hits::default();
    let (mut x, mut y) = (m, m);
    for p in pickers {
        // as wide as its longest choice, so the box keeps its size whichever is chosen
        let bw = (widest(p, true) + (2.0 * PAD + ARROW) * k).ceil().min((w - 2.0 * m).max(1.0));
        if x > m && x + bw > (w - m).min(w * ROW) {
            (x, y) = (m, y + bh + gap);
        }
        hits.boxes.push((p.kind, (x.round(), y.round(), bw, bh)));
        x += bw + gap;
    }
    let Some(i) = open.and_then(|o| pickers.iter().position(|p| p.kind == o)) else { return hits };
    let (p, b, n) = (&pickers[i], hits.boxes[i].1, pickers[i].items.len());
    // the power buttons' row starts at h - (margin + height); the list stops a gap above it
    let bottom = h - m - bh - gap;
    let fits = |top: f32| (((bottom - top) / bh).floor() as usize).max(1);
    let mut top = hits.boxes.iter().map(|(_, r)| r.1 + r.3).fold(0.0f32, f32::max) + gap / 2.0;
    let mut per_column = fits(top);
    if per_column < n {
        // too long to go under the boxes in one column: it starts at the top, over them (it is open, they wait)
        top = m;
        per_column = fits(top);
    }
    let columns = n.div_ceil(per_column).max(1);
    // (as wide as the longest name, or as the columns may be to stand beside each other)
    let most = ((w - 2.0 * m - (columns - 1) as f32 * gap) / columns as f32).floor().max(1.0);
    let names = (widest(p, false) + 2.0 * PAD * k).ceil().min(most);
    let rw = if columns == 1 { names.max(b.2) } else { names };
    let total = columns as f32 * rw + (columns - 1) as f32 * gap;
    // under its box, moved left when the columns would leave the picture
    let x0 = b.0.min(w - m - total).max(m);
    for item in 0..n {
        let (col, row) = (item / per_column, item % per_column);
        hits.rows.push((item, ((x0 + col as f32 * (rw + gap)).round(), (top + row as f32 * bh).round(), rw, bh)));
    }
    hits
}

/// How far to the right and down the closed boxes reach, 0 without any.
pub fn reach(fonts: &Fonts, w: f32, pickers: &[Picker], k: f32) -> (f32, f32) {
    let boxes = layout(fonts, w, 0.0, pickers, None, k).boxes;
    boxes.iter().fold((0.0, 0.0), |far, (_, r)| (far.0.max(r.0 + r.2), far.1.max(r.1 + r.3)))
}

/// A dark ground of their own for the drop-downs, in the look of their lists, in the designs that have characters or the bare
/// wallpaper there: drawn before them.
pub fn ground(pix: &mut Pixmap, hits: &Hits, d: Design, look: &Look) {
    if look.high_contrast || !matches!(d, Design::Characters | Design::Doors) {
        return;
    }
    for &(_, (x, y, w, h)) in &hits.boxes {
        fill_rounded(pix, x, y, w, h, h / 2.0, design::at(look.tones.list, LIST));
    }
}

/// Draws the drop-downs where `hits` puts them, in the look of the power buttons: `look`'s high contrast (black, outlined in
/// white, the accent made readable on black) or the usual translucent white; an open box outlined in the accent, the chosen
/// row of its list filled with it.
pub fn draw(pix: &mut Pixmap, fonts: &Fonts, pickers: &[Picker], hits: &Hits, open: Option<Pick>, look: &Look, accent: Rgba) {
    let k = design::power_scale(look);
    let hc = look.high_contrast;
    let (text, accent, on_accent) = if hc {
        ((255, 255, 255, 255), design::readable_on_black(accent), (0, 0, 0, 255))
    } else {
        (look.tones.text, accent, design::on(accent))
    };
    let (size, wide) = (POWER_TEXT * k, pix.width() as f32);
    for (p, &(kind, (x, y, w, h))) in pickers.iter().zip(&hits.boxes) {
        fill_rounded(pix, x, y, w, h, h / 2.0, if hc { (0, 0, 0, 255) } else { (255, 255, 255, 26) });
        if hc {
            stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), (h - 2.0) / 2.0, 2.0, (255, 255, 255, 255));
        }
        if open == Some(kind) {
            let (o, width) = if hc { (5.0, 3.0) } else { (3.0, 2.0) };
            stroke_rounded(pix, (x - o, y - o, w + 2.0 * o, h + 2.0 * o), (h + 2.0 * o) / 2.0, width, (accent.0, accent.1, accent.2, 255));
        }
        draw::draw_text(pix, &fonts.regular, size, x + PAD * k, y + h / 2.0, text, &p.in_box(p.chosen, fonts, wide, k));
        arrow(pix, x + w - (PAD + 4.0) * k, y + h / 2.0, 5.0 * k, text);
    }
    let Some(p) = open.and_then(|o| pickers.iter().find(|p| p.kind == o)) else { return };
    if hits.rows.is_empty() {
        return;
    }
    // the list on a panel of its own, so it reads over whatever the design drew there
    let (x0, y0) = hits.rows.iter().fold((f32::MAX, f32::MAX), |a, (_, r)| (a.0.min(r.0), a.1.min(r.1)));
    let (x1, y1) = hits.rows.iter().fold((0.0f32, 0.0f32), |a, (_, r)| (a.0.max(r.0 + r.2), a.1.max(r.1 + r.3)));
    let pad = 4.0 * k;
    let panel = (x0 - pad, y0 - pad, x1 - x0 + 2.0 * pad, y1 - y0 + 2.0 * pad);
    fill_rounded(pix, panel.0, panel.1, panel.2, panel.3, 14.0 * k, if hc { (0, 0, 0, 255) } else { design::at(look.tones.list, LIST) });
    if hc {
        stroke_rounded(pix, panel, 14.0 * k, 2.0, (255, 255, 255, 255));
    }
    for &(item, (x, y, w, h)) in &hits.rows {
        let chosen = item == p.chosen;
        if chosen {
            fill_rounded(
                pix,
                x + 2.0,
                y + 2.0,
                w - 4.0,
                h - 4.0,
                (h - 4.0) / 2.0,
                if hc { accent } else { (accent.0, accent.1, accent.2, 235) },
            );
        }
        let font = if chosen { &fonts.bold } else { &fonts.regular };
        let name = cut(&fonts.bold, size, &p.in_row(item, fonts, wide, k), w - 2.0 * PAD * k);
        draw::draw_text(pix, font, size, x + PAD * k, y + h / 2.0, if chosen { on_accent } else { text }, &name);
    }
}

/// A small arrow pointing down, centred on (cx, cy), `r` from its middle to its corners.
fn arrow(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r, cy - r * 0.5);
    pb.line_to(cx + r, cy - r * 0.5);
    pb.line_to(cx, cy + r * 0.6);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::{paint_all, power_layout, power_scale, Scene, ALL};
    use crate::osk;
    use crate::readable::tests::PLACES;

    fn overlap(a: Rect, b: Rect) -> bool {
        a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
    }

    fn scene<'a>(fonts: &'a Fonts, power: &'a [design::PowerButton<'a>], look: Look) -> Scene<'a> {
        Scene {
            fonts,
            user: "example",
            dots: 0,
            waiting: false,
            message: "Yggdrasil session \u{b7} F2 to change \u{b7} Up/Down: switch user",
            hint: true,
            time: "12:00".into(),
            date: "Wednesday, 2 December".into(),
            greeting: "Good morning,".into(),
            wall: None,
            blurred: None,
            avatar: None,
            initials: Some("E"),
            accent: (40, 160, 120, 255),
            power,
            drops: (0.0, 0.0),
            field_focus: true,
            look,
            characters: None,
            falling: false,
            evening: true,
        }
    }

    /// On a white wallpaper, the worst there is for their light text.
    #[test]
    fn the_drop_downs_read_where_the_design_has_no_dark_ground_for_them() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let items = ["example".to_string()];
        let pickers = [Picker { kind: Pick::Account, items: &items, chosen: 0 }];
        let hits = layout(&fonts, 1280.0, 720.0, &pickers, None, 1.0);
        for d in [Design::Characters, Design::Doors] {
            let mut pix = Pixmap::new(1280, 720).unwrap();
            pix.fill(Color::WHITE);
            ground(&mut pix, &hits, d, &Look::default());
            draw(&mut pix, &fonts, &pickers, &hits, None, &Look::default(), (40, 160, 120, 255));
            let (x, y, _, h) = hits.boxes[0].1;
            let c = pix.pixel((x + h / 2.0) as u32, y as u32 + 2).unwrap();
            let contrast = yggdrasil_conf::contrast::ratio([240, 236, 250], [c.red(), c.green(), c.blue()]);
            assert!(contrast >= yggdrasil_conf::contrast::TEXT, "{d:?}: {contrast:.2}:1 on {c:?}");
        }
    }

    /// Mist has its date and its clock at the top, in the middle: the drop-downs stand above all that is written, in one row or in two.
    #[test]
    fn the_drop_downs_never_stand_on_what_mist_says() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let power = [design::PowerButton { label: "Shut down", question: "Shut down now?", focused: false, asking: false }];
        let (short, long) = (["example", "demo"].map(String::from), ["example", "A session with a long name"].map(String::from));
        let (mut clocks, mut in_two) = (0, 0);
        for (w, h) in [(1280u32, 720u32), (1920, 1080), (800, 1280), (1024, 600), (3440, 1440), (600, 1024), (800, 480)] {
            // (two rows and the keyboard leave nothing of the smallest)
            let items = if h < 600 { &short } else { &long };
            let pickers = [Pick::Session, Pick::Account].map(|kind| Picker { kind, items, chosen: 0 });
            for (text, shown) in [(1.0, false), (1.0, true), (1.5, false), (1.75, false), (1.75, true), (2.5, false), (2.5, true)] {
                let look = Look { text, ..Look::default() };
                let drops = reach(&fonts, w as f32, &pickers, power_scale(&look));
                let drawn = |time: &str, date: &str, user| {
                    let mut pix = Pixmap::new(w, h).unwrap();
                    let s = Scene { time: time.into(), date: date.into(), user, drops, ..scene(&fonts, &power, look) };
                    let hits = paint_all(Design::Mist, &mut pix, &s, &osk::Keyboard { shown, ..Default::default() });
                    (pix, hits)
                };
                let what = format!("{w}x{h}, text {text}, keyboard {shown}");
                let ((with, hits), (without, _)) = (drawn("12:00", "Wednesday, September 30, 2026", "example"), drawn("", "", ""));
                clocks += u32::from(with != drawn("", "", "example").0);
                let boxes = layout(&fonts, w as f32, hits.design_h, &pickers, None, power_scale(&look)).boxes;
                in_two += u32::from(boxes[0].1 .1 != boxes[1].1 .1);
                assert!(boxes.iter().all(|(_, b)| b.1 + b.3 <= drops.1), "{what}: {boxes:?} and {drops:?}");
                let clear = (0..(drops.1 as u32).min(h) * w).all(|i| with.pixels()[i as usize] == without.pixels()[i as usize]);
                assert!(clear, "{what}: something is written above {drops:?}");
                assert!(boxes.iter().all(|(_, b)| !overlap(*b, hits.osk_button)), "{what}: {boxes:?} and {:?}", hits.osk_button);
            }
        }
        assert!(clocks > 30 && in_two > 5, "the clock is there {clocks} times, the drop-downs in two rows {in_two} times");
    }

    /// The drop-downs on Mist over a white wallpaper, with the clock under them and where there is no room for it.
    #[test]
    fn the_drop_downs_read_over_mist() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let power = [design::PowerButton { label: "Shut down", question: "Shut down now?", focused: false, asking: false }];
        let items = ["example", "demo"].map(String::from);
        let pickers = [Pick::Session, Pick::Account].map(|kind| Picker { kind, items: &items, chosen: 0 });
        for (w, h, text, shown) in [(1280u32, 720u32, 1.0, false), (1024, 600, 1.0, true), (1024, 600, 2.0, false), (1024, 600, 2.5, true)]
        {
            let look = Look { text, ..Look::default() };
            let mut white = Pixmap::new(w, h).unwrap();
            white.fill(Color::WHITE);
            let drops = reach(&fonts, w as f32, &pickers, power_scale(&look));
            let s = Scene { wall: Some(&white), blurred: Some(&white), drops, ..scene(&fonts, &power, look) };
            let mut pix = Pixmap::new(w, h).unwrap();
            let room = paint_all(Design::Mist, &mut pix, &s, &osk::Keyboard { shown, ..Default::default() }).design_h;
            let hits = layout(&fonts, w as f32, room, &pickers, None, power_scale(&look));
            draw(&mut pix, &fonts, &pickers, &hits, None, &look, s.accent);
            for &(kind, (x, y, bw, h)) in &hits.boxes {
                for (px, py) in [(x + h / 2.0, y + 2.0), (x + bw / 2.0, y + h - 3.0)] {
                    let c = pix.pixel(px as u32, py as u32).unwrap();
                    let contrast = yggdrasil_conf::contrast::ratio([240, 236, 250], [c.red(), c.green(), c.blue()]);
                    assert!(contrast >= crate::readable::SMALL, "{w}x{room}, text {text}, {kind:?}: {contrast:.2}:1 on {c:?}");
                }
            }
        }
    }

    #[test]
    fn the_drop_downs_and_their_lists_never_cover_the_power_buttons_the_keyboard_or_its_button_in_any_design() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let labels = ["Sleep", "Restart", "Shut down"];
        let power: Vec<design::PowerButton> =
            labels.iter().map(|label| design::PowerButton { label, question: "Shut down now?", focused: false, asking: false }).collect();
        let sessions: Vec<String> = ["Yggdrasil", "Plasma (Wayland)", "Sway", "A session with a long name"].map(String::from).to_vec();
        let accounts: Vec<String> = ["example", "demo"].map(String::from).to_vec();
        let long: Vec<String> = ["example", "Maximiliana Wilhelmina Montgomery-Wolkenstein von Hohenwalde"].map(String::from).to_vec();
        for ((_, d), accounts) in ALL.into_iter().flat_map(|d| [(d, &accounts), (d, &long)]) {
            let pickers =
                [Picker { kind: Pick::Session, items: &sessions, chosen: 0 }, Picker { kind: Pick::Account, items: accounts, chosen: 1 }];
            for look in [
                Look::default(),
                Look { text: 1.5, high_contrast: true, ..Look::default() },
                Look { text: 2.5, high_contrast: false, ..Look::default() },
            ] {
                for (w, h) in [(1280u32, 720u32), (1920, 1080), (800, 1280), (1024, 600)] {
                    for kb in [osk::Keyboard::default(), osk::Keyboard { shown: true, ..Default::default() }] {
                        let mut pix = Pixmap::new(w, h).unwrap();
                        let k = power_scale(&look);
                        // (the designs keep out of the boxes' corner, as in the greeter)
                        let s = Scene { drops: reach(&fonts, w as f32, &pickers, k), ..scene(&fonts, &power, look) };
                        let drawn = paint_all(d, &mut pix, &s, &kb);
                        let buttons = power_layout(&fonts, w as f32, drawn.design_h, &labels, k);
                        for open in [None, Some(Pick::Session), Some(Pick::Account)] {
                            let hits = layout(&fonts, w as f32, drawn.design_h, &pickers, open, k);
                            let what = format!("{d:?} {look:?} {w}x{h} keyboard {} open {open:?} {}", kb.shown, accounts[1]);
                            assert_eq!(hits.boxes.len(), 2, "{what}");
                            assert_eq!(hits.rows.len(), open.map_or(0, |o| if o == Pick::Session { 4 } else { 2 }), "{what}");
                            let mut parts: Vec<Rect> = hits.boxes.iter().map(|b| b.1).collect();
                            parts.extend(hits.rows.iter().map(|r| r.1));
                            // (but for the keyboard's button, which the open list may cover where a name is long)
                            let apart = if accounts == &long && look.text > 1.0 && (w, h) != (1920, 1080) { 2 } else { parts.len() };
                            for (i, r) in parts.iter().enumerate() {
                                assert!(
                                    r.0 >= 0.0 && r.1 >= 0.0 && r.0 + r.2 <= w as f32 && r.1 + r.3 <= drawn.design_h,
                                    "{what}: {r:?} inside"
                                );
                                assert!(
                                    i >= apart || !overlap(*r, drawn.osk_button),
                                    "{what}: {r:?} on the keyboard's button {:?}",
                                    drawn.osk_button
                                );
                                for b in &buttons {
                                    assert!(!overlap(*r, *b), "{what}: {r:?} on a power button {b:?}");
                                }
                                for key in &drawn.keys {
                                    assert!(!overlap(*r, key.rect), "{what}: {r:?} on a key {:?}", key.rect);
                                }
                            }
                            // the boxes do not cover each other, nor the rows one another
                            assert!(!overlap(hits.boxes[0].1, hits.boxes[1].1), "{what}");
                            for (i, a) in hits.rows.iter().enumerate() {
                                assert!(hits.rows[i + 1..].iter().all(|b| !overlap(a.1, b.1)), "{what}");
                            }
                            draw(&mut pix, &fonts, &pickers, &hits, open, &look, s.accent);
                        }
                    }
                }
            }
        }
    }

    /// Where little room is left above the keyboard the accounts stand in several columns, and all of them are in the picture.
    #[test]
    fn every_account_can_be_tapped_when_there_are_many_with_long_names() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let long = "Maximiliana Wilhelmina Montgomery-Wolkenstein von Hohenwalde";
        let accounts =
            ["Example User", "Maria Fernanda Rodriguez", long, "demo", &format!("{} (a)", &long[..45]), &format!("{} (b)", &long[..45])];
        let accounts = accounts.map(String::from);
        for (n, (w, h)) in (2..=accounts.len()).flat_map(|n| [(1024u32, 330u32), (1280, 400), (768, 560), (1920, 600)].map(|at| (n, at))) {
            for text in [1.0, 1.5, 1.75, 2.5] {
                let look = Look { text, high_contrast: true, ..Look::default() };
                let (k, what) = (power_scale(&look), format!("{n} accounts, {w}x{h}, text {text}"));
                let pickers = [Picker { kind: Pick::Account, items: &accounts[accounts.len() - n..], chosen: 0 }];
                let hits = layout(&fonts, w as f32, h as f32, &pickers, Some(Pick::Account), k);
                assert_eq!(hits.rows.len(), n, "{what}");
                PLACES.set(Some(vec![]));
                draw(&mut Pixmap::new(w, h).unwrap(), &fonts, &pickers, &hits, Some(Pick::Account), &look, (40, 160, 120, 255));
                let words = PLACES.take().unwrap();
                let mut said: Vec<&str> = vec![];
                for (i, (_, r)) in hits.rows.iter().enumerate() {
                    assert!(r.0 >= 0.0 && r.0 + r.2 <= w as f32 && r.1 + r.3 <= h as f32, "{what}: {r:?} leaves the picture");
                    assert!(hits.rows[i + 1..].iter().all(|b| !overlap(*r, b.1)), "{what}: {r:?} on another row");
                    // (the last: the list may lie on its box)
                    let name = words
                        .iter()
                        .rfind(|(_, _, at)| at.0 >= r.0 && at.1 >= r.1 - 1.0 && at.1 + at.3 <= r.1 + r.3 + 1.0 && at.0 < r.0 + r.2);
                    let (name, _, at) = name.unwrap_or_else(|| panic!("{what}: no name on {r:?}: {words:?}"));
                    assert!(at.0 + at.2 <= r.0 + r.2, "{what}: {name:?} goes past its row {r:?}");
                    assert!(!said.contains(&name.as_str()), "{what}: {name:?} twice");
                    said.push(name);
                }
            }
        }
    }

    #[test]
    fn a_tap_finds_the_box_and_the_row_and_the_chosen_row_is_in_the_accent() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let sessions: Vec<String> = ["First", "Second"].map(String::from).to_vec();
        let pickers = [Picker { kind: Pick::Session, items: &sessions, chosen: 0 }];
        let closed = layout(&fonts, 1280.0, 720.0, &pickers, None, 1.0);
        assert!(closed.rows.is_empty());
        let b = closed.boxes[0].1;
        assert_eq!((b.0, b.1, b.3), (28.0, 28.0, 40.0), "top left, at the power buttons' margin and height");
        assert_eq!(closed.box_at(b.0 + 5.0, b.1 + 20.0), Some(Pick::Session));
        assert_eq!(closed.box_at(b.0 - 5.0, b.1 + 20.0), None);
        let open = layout(&fonts, 1280.0, 720.0, &pickers, Some(Pick::Session), 1.0);
        assert_eq!(open.boxes, closed.boxes, "opening moves nothing");
        let second = open.rows[1].1;
        assert!(second.1 > open.rows[0].1 .1 && open.rows[0].1 .1 >= b.1 + b.3, "the list under the box, in order");
        assert_eq!(open.row_at(second.0 + 10.0, second.1 + 10.0), Some(1));
        let look = Look { text: 1.0, high_contrast: true, ..Look::default() };
        let mut pix = Pixmap::new(1280, 720).unwrap();
        draw(&mut pix, &fonts, &pickers, &open, Some(Pick::Session), &look, (40, 160, 120, 255));
        let a = design::readable_on_black((40, 160, 120, 255));
        let first = open.rows[0].1;
        let c = pix.pixel((first.0 + first.2 - 12.0) as u32, (first.1 + first.3 / 2.0) as u32).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (a.0, a.1, a.2), "the chosen row in the accent made readable");
        let c = pix.pixel((second.0 + second.2 - 12.0) as u32, (second.1 + second.3 / 2.0) as u32).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (0, 0, 0), "the other on black");
    }

    #[test]
    fn what_is_too_long_ends_in_an_ellipsis() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let (font, text) = (&fonts.bold, "Example Zo\u{eb} User");
        let long = draw::text_width(font, 16.0, text);
        assert_eq!(cut(font, 16.0, text, long), text);
        let mut before = text.len() + 1;
        for room in (1..8).rev().map(|i| long * i as f32 / 8.0) {
            let short = cut(font, 16.0, text, room);
            let start = short.strip_suffix('…').unwrap();
            assert!(text.starts_with(start) && !start.ends_with(' ') && start.len() < before, "{short:?}");
            assert!(draw::text_width(font, 16.0, &short) <= room || start.is_empty(), "{short:?} in {room}");
            before = start.len() + 1;
        }
        assert_eq!(cut(font, 16.0, text, 0.0), "…");
        // what tells two people of the same name apart stays
        let two = ["a", "b"].map(|account| cut(font, 16.0, &format!("{text} ({account})"), long));
        assert!(two[0].ends_with("… (a)") && two[1].ends_with("… (b)") && two[0].starts_with("Example"), "{two:?}");
        assert!(cut(font, 16.0, &format!("{text} ({text} {text})"), long).starts_with("Example"));
        assert_eq!(cut(font, 16.0, "", 0.0), "");
    }
}
