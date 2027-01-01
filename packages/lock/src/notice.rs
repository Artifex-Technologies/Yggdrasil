//! The login screen's box (YGG-558): what stands in the way of a restart or a shutdown (power.rs), in the words of the operating
//! system or of the program that holds the computer. It has a title and a text and, when an update left something to repair, the
//! command for that, to be typed by hand once somebody has signed in. When there is a question with it, its last words are how to
//! answer: it may lie over the line under the field that says so otherwise, and that line is empty while a box is there.
//!
//! It goes over the design and the drop-downs, into the middle of the room that the power buttons and the on-screen keyboard leave
//! (`layout`), so it covers none of their buttons and keys. It grows with the login screen's text size. A box that does not fit
//! then is written smaller, down to `LEAST`; after that its text is cut short, and only that: the title says what it is about, and
//! half a command is another command.

use ab_glyph::{Font, FontVec, ScaleFont};
use tiny_skia::Pixmap;

use crate::design::{self, Look, Scene, POWER_GAP, POWER_H, POWER_MARGIN};
use crate::draw::{self, fill_rounded, stroke_rounded, Fonts, Rgba};
use crate::picker::Rect;

/// Over the command.
const REPAIR: &str = "To fix this, sign in and run this command in a terminal:";

/// The words of a box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    /// What repairs it, to be typed by hand; empty when there is none.
    pub command: String,
    /// The question that comes with it and how to answer that; empty when nothing is asked.
    pub answer: String,
    /// It is what an update left to repair, not what holds the computer or why something was refused.
    pub broken: bool,
}

impl Notice {
    /// Its parts from top to bottom: the title, the text, with a command what it is for and the command itself, and with a question
    /// how to answer.
    fn parts(&self) -> Vec<(Part, &str)> {
        let mut parts = vec![(Part::Title, &self.title[..]), (Part::Text, &self.text)];
        if !self.command.is_empty() {
            parts.extend([(Part::Repair, REPAIR), (Part::Command, &self.command)]);
        }
        if !self.answer.is_empty() {
            parts.push((Part::Answer, &self.answer));
        }
        parts
    }

    /// The words of each part, for a screen reader's tree.
    pub fn words(&self) -> Vec<String> {
        self.parts().into_iter().map(|p| p.1.into()).collect()
    }

    /// All of it, to be read out.
    pub fn says(&self) -> String {
        format!("{}. {}", self.title, self.words()[1..].join("\n"))
    }
}

/// The text's size at 720 lines and the usual look (as the messages under the field), and the least one.
const USUAL: f32 = 16.0;
const LEAST: f32 = 13.0;
/// The box stays this far from the edges of the screen, in pixels.
const MARGIN: f32 = 8.0;

// The measures of the box, as parts of its text's size.
const TITLE: f32 = 1.3;
const LINE: f32 = 1.25;
/// The room left and right of the words. The coloured edge is in the left one.
const LEFT: f32 = 1.6;
const RIGHT: f32 = 1.3;
/// The room over the title and under the last line.
const ENDS: f32 = 1.1;
/// The room around the command on its strip, and how far a line of it is set in that goes on with another word.
const STRIP: (f32, f32) = (0.7, 0.45);
const SET_IN: f32 = 2.0;
/// A space in the command: wider than the font's, so that nobody has to guess where one is.
const SPACE: f32 = 0.4;
/// How much of the room between its lines and around them a box keeps that would not fit otherwise.
const TIGHT: f32 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Title,
    Text,
    Repair,
    Command,
    Answer,
}

impl Part {
    /// How big its letters are.
    fn size(self) -> f32 {
        if self == Part::Title {
            TITLE
        } else {
            1.0
        }
    }

    /// The room over it.
    fn over(self) -> f32 {
        match self {
            Part::Title => ENDS,
            Part::Text => 0.4,
            Part::Repair | Part::Answer => 0.7,
            Part::Command => 0.3 + STRIP.1,
        }
    }
}

/// A line of the box.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    part: Part,
    text: String,
    /// It goes on inside a word that the line before began.
    inside: bool,
    /// How wide it is, and how far it is set in, as parts of the text's size.
    wide: f32,
    set_in: f32,
    /// Its left end and its middle, in the picture's pixels.
    x: f32,
    cy: f32,
}

/// The box as it is drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    pub rect: Rect,
    /// The size of its text.
    size: f32,
    lines: Vec<Line>,
    /// What the command stands on.
    strip: Option<Rect>,
}

/// One part's words, and where each letter begins and ends at size 1: that is measured once, since it grows evenly with the size.
struct Measured<'a> {
    part: Part,
    text: &'a str,
    /// Its place in `text`, its left and its right end.
    letters: Vec<(usize, f32, f32)>,
}

impl<'a> Measured<'a> {
    fn new(fonts: &Fonts, part: Part, text: &'a str) -> Measured<'a> {
        let font = font(fonts, part).as_scaled(part.size());
        let (mut x, mut before) = (0.0, None);
        let letter = |(at, c)| {
            if part == Part::Command && c == ' ' {
                (x, before) = (x + SPACE, None);
                return (at, x - SPACE, x);
            }
            let id = font.glyph_id(c);
            let left = x + before.replace(id).map_or(0.0, |b| font.kern(b, id));
            x = left + font.h_advance(id);
            (at, left, x)
        };
        let letters = text.char_indices().map(letter).collect();
        Measured { part, text, letters }
    }

    /// Its lines, none wider than `width`: broken between words, and a word that is longer than a line where the line ends. A line
    /// of the command that begins with another word is set in, and one that goes on inside a word is not, as in a terminal: so it
    /// neither looks like a second command nor hides where a space is.
    fn lines(&self, width: f32) -> Vec<Line> {
        let l = &self.letters;
        let space = |i: usize| self.text.as_bytes()[l[i].0] == b' ';
        let (mut lines, mut from, mut inside) = (vec![], 0, false);
        while from < l.len() {
            let set_in = if self.part == Part::Command && from > 0 && !inside { SET_IN } else { 0.0 };
            // (one letter at least, however narrow the line is)
            let mut to = (from + 1..l.len()).find(|&i| l[i].2 - l[from].1 > width - set_in).unwrap_or(l.len());
            let mut breaks = to < l.len() && !space(to);
            if let Some(i) = (from + 1..to).rev().find(|&i| breaks && space(i)) {
                (to, breaks) = (i, false);
            }
            let text = &self.text[l[from].0..l.get(to).map_or(self.text.len(), |l| l.0)];
            let wide = l[to - 1].2 - l[from].1;
            lines.push(Line { part: self.part, text: text.into(), inside, wide, set_in, x: 0.0, cy: 0.0 });
            // (the space where it is broken is not shown)
            (from, inside) = (if breaks { to } else { to + 1 }, breaks);
        }
        lines
    }
}

fn font(fonts: &Fonts, part: Part) -> &FontVec {
    if part == Part::Title {
        &fonts.bold
    } else {
        &fonts.regular
    }
}

/// Where the box goes over a login screen `w` x `h` whose design is `design_h` high (less than `h` while the on-screen keyboard
/// shows), and what stands on each of its lines.
pub fn layout(fonts: &Fonts, n: &Notice, w: f32, h: f32, design_h: f32, look: &Look) -> Placed {
    let parts: Vec<Measured> = n.parts().into_iter().map(|(part, text)| Measured::new(fonts, part, text)).collect();
    let bottom = design_h - (POWER_MARGIN + POWER_H + POWER_GAP) * design::power_scale(look);
    let room = (MARGIN, MARGIN, w - 2.0 * MARGIN, bottom - MARGIN);
    let unit = (h / 720.0).max(1.0);
    let (mut size, least) = (USUAL * unit * look.text.clamp(1.0, 2.5), LEAST * unit);
    // (below the least size only when not even one line of the text fits beside all that has to be there)
    while size > 1.0 {
        if let Some(placed) = place(fonts, &parts, room, size, size <= least) {
            return placed;
        }
        let smaller = size * 0.96;
        size = if size > least { smaller.max(least) } else { smaller };
    }
    Placed::default()
}

/// The box in `room` with its text in `size`, when it fits; `cut`: with as much of its text as does.
fn place(fonts: &Fonts, parts: &[Measured], room: Rect, size: f32, cut: bool) -> Option<Placed> {
    let (across, tall) = (room.2 / size - LEFT - RIGHT, room.3 / size);
    let command = parts.iter().any(|p| p.part == Part::Command);
    let spaces = parts.iter().map(|p| p.part.over()).sum::<f32>() + ENDS + if command { STRIP.1 } else { 0.0 };
    let lines = |width: f32| -> Vec<Line> {
        parts.iter().flat_map(|p| p.lines(if p.part == Part::Command { width - 2.0 * STRIP.0 } else { width })).collect()
    };
    let words = |lines: &[Line]| lines.iter().map(|l| l.part.size() * LINE).sum::<f32>();
    // no wider than reads well, unless it does not fit then, and no word of the command broken while there is another way
    let whole = |lines: &Vec<Line>| !lines.iter().any(|l| l.part == Part::Command && l.inside);
    let fits = |lines: &Vec<Line>| whole(lines) && words(lines) + spaces <= tall;
    let widths = [32.0, 44.0, 60.0].into_iter().filter(|w| *w < across);
    let mut lines = widths.map(lines).find(fits).unwrap_or_else(|| lines(across));
    if !cut && !whole(&lines) {
        return None;
    }
    let over = words(&lines) + TIGHT * spaces - tall;
    if over > 0.0 {
        let of_text = |l: &Line| l.part == Part::Text;
        let (first, all) = (lines.iter().position(of_text)?, lines.iter().filter(|l| of_text(l)).count());
        let keep = all.checked_sub((over / LINE).ceil() as usize).filter(|n| cut && *n > 0)?;
        lines.drain(first + keep..first + all);
        shorten(&mut lines[first + keep - 1], font(fonts, Part::Text), across);
    }
    let air = ((tall - words(&lines)) / spaces).min(1.0) * size;
    let wide = lines.iter().map(|l| l.wide + l.set_in + if l.part == Part::Command { 2.0 * STRIP.0 } else { 0.0 }).fold(0.0, f32::max);
    let (w, h) = (((wide + LEFT + RIGHT) * size).ceil(), (words(&lines) * size + spaces * air).ceil());
    let (x, y) = ((room.0 + (room.2 - w) / 2.0).round(), (room.1 + (room.3 - h) / 2.0).round());
    let (mut at, mut part, mut strip) = (y, None, None::<(f32, f32)>);
    for l in &mut lines {
        let before = part.replace(l.part);
        if before != Some(l.part) {
            // (the strip reaches below the command)
            at += (l.part.over() + if before == Some(Part::Command) { STRIP.1 } else { 0.0 }) * air;
        }
        let tall = l.part.size() * LINE * size;
        l.x = x + (LEFT + l.set_in) * size;
        l.cy = at + tall / 2.0;
        if l.part == Part::Command {
            l.x += STRIP.0 * size;
            let top = strip.map_or(at - STRIP.1 * air, |s| s.0);
            strip = Some((top, at + tall + STRIP.1 * air));
        }
        at += tall;
    }
    let strip = strip.map(|(top, bottom)| (x + LEFT * size, top, wide * size, bottom - top));
    Some(Placed { rect: (x, y, w, h), size, lines, strip })
}

/// Ends the last line that is left of a text with "\u{2026}", after a whole word.
fn shorten(line: &mut Line, font: &FontVec, width: f32) {
    loop {
        let words = line.text.trim_end_matches([' ', '.', ',', ';', ':']);
        let short = format!("{words}\u{2026}");
        let wide = draw::text_width(font, 1.0, &short);
        if wide <= width || words.is_empty() {
            (line.text, line.wide) = (short, wide);
            return;
        }
        // a word less, or a letter less of the only one
        let end = words.rfind(' ').or(words.char_indices().next_back().map(|c| c.0)).unwrap_or(0);
        line.text.truncate(end);
    }
}

/// The colour of the edge of what an update left to repair; in high contrast 13:1 on black.
const AMBER: Rgba = (201, 146, 58, 255);
const BRIGHT_AMBER: Rgba = (255, 196, 70, 255);

/// Draws the box where `layout` puts it, in the dark colour of the login screen's lists (nothing of what is under it shines through:
/// that is text too), or black with a white outline in high contrast.
pub fn draw(pix: &mut Pixmap, s: &Scene, n: &Notice, p: &Placed) {
    let ink = design::ink(s);
    let ((x, y, w, h), r) = (p.rect, 0.9 * p.size);
    fill_rounded(pix, x, y, w, h, r, ink.or(s.look.tones.list, (0, 0, 0, 255)));
    stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), r - 1.0, 2.0, ink.or((255, 255, 255, 40), (255, 255, 255, 255)));
    let edge = if n.broken { ink.or(AMBER, BRIGHT_AMBER) } else { ink.accent };
    let (left, wide) = ((0.65 * p.size).round(), (0.25 * p.size).round());
    fill_rounded(pix, x + left, y + left, wide, h - 2.0 * left, wide / 2.0, edge);
    if let Some((x, y, w, h)) = p.strip {
        fill_rounded(pix, x, y, w, h, 0.4 * p.size, ink.or((255, 255, 255, 26), (56, 56, 56, 255)));
    }
    for l in &p.lines {
        let (font, size) = (font(s.fonts, l.part), p.size * l.part.size());
        let color = if matches!(l.part, Part::Repair | Part::Answer) { ink.dim } else { ink.text };
        if l.part != Part::Command {
            draw::draw_text(pix, font, size, l.x, l.cy, color, &l.text);
            continue;
        }
        // word by word, for its wider spaces
        let mut x = l.x;
        for word in l.text.split(' ') {
            draw::draw_text(pix, font, size, x, l.cy, color, word);
            x += draw::text_width(font, size, word) + SPACE * size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::{paint_all, power_layout, power_scale, PowerButton, ALL};
    use crate::osk;

    const REPAIR_IT: &str = "run0 labyrinth-package-hold repair";
    const ANSWER: &str = "Restart now? Click again or press Enter to confirm, or Esc to cancel";

    fn note(title: &str, text: &str, command: &str) -> Notice {
        Notice { title: title.into(), text: text.into(), command: command.into(), answer: ANSWER.into(), broken: true }
    }

    fn hold() -> Notice {
        let text = "61 of 290 complete. You can restart when the updates are finished.".into();
        Notice { title: "Updates in progress".into(), text, command: String::new(), answer: String::new(), broken: false }
    }

    /// What Labyrinth OS's labyrinth-package-hold writes.
    fn real() -> Vec<Notice> {
        let stay = "Please do not restart, switch off or hibernate before that is repaired.";
        [
            "The kernel linux-cachyos does not have all of the files to start with.",
            "The kernels linux-cachyos, linux-cachyos-lts and linux-lts do not have all of the files to start with. \
             An update was cut short in the middle of lib32-mesa, mesa, systemd and 14 others.",
            "No kernel is installed.",
        ]
        .map(|why| note("This computer may not start again", &format!("{why} {stay}"), REPAIR_IT))
        .into_iter()
        .chain([note("An update was cut short", &format!("Some programs may be only half updated. {stay}"), REPAIR_IT)])
        .collect()
    }

    /// As much of `words` as `max` letters hold.
    fn filled(words: &str, max: usize) -> String {
        words.chars().cycle().take(max).collect::<String>().trim().to_string()
    }

    fn all() -> Vec<(&'static str, Notice)> {
        let long = "Please do not restart, switch off or hibernate before that is repaired. ";
        let mut all: Vec<_> = real().into_iter().map(|n| ("real", n)).collect();
        all.extend([
            ("hold", hold()),
            ("without a command", note("This computer may not start again", "The note that says what cannot be read.", "")),
            ("longest", note(&filled("May not start again ", 80), &filled(long, 1000), &filled("run0 repair --all ", 200))),
            ("one word", note(&"T".repeat(80), &"a".repeat(1000), &"c".repeat(200))),
            ("wide", note(&"W".repeat(80), &filled("WWWWW ", 1000), &filled("WWWW ", 200))),
            ("one wide word", note(&"\u{6f22}".repeat(80), &"\u{6f22}".repeat(1000), &"W".repeat(200))),
            (
                "right to left",
                note(
                    &filled("\u{5d0}\u{5dc}\u{5e7}\u{5d8} ", 80),
                    &filled("\u{645}\u{631}\u{62d}\u{628}\u{627} \u{5e9}\u{5dc}\u{5d5}\u{5dd} ", 1000),
                    REPAIR_IT,
                ),
            ),
        ]);
        all
    }

    const SCREENS: [(u32, u32); 5] = [(1280, 720), (1920, 1080), (3440, 1440), (800, 1280), (1024, 600)];

    fn looks() -> [Look; 3] {
        [
            Look::default(),
            Look { text: 1.5, high_contrast: true, ..Look::default() },
            Look { text: 2.5, high_contrast: false, ..Look::default() },
        ]
    }

    /// The login screen while Restart asks, or while it only has the keyboard.
    fn power(asking: bool) -> [PowerButton<'static>; 3] {
        [("Suspend", "Suspend now?"), ("Restart", "Restart now?"), ("Shut down", "Shut down now?")].map(|(label, question)| PowerButton {
            label,
            question,
            focused: label == "Restart",
            asking: asking && label == "Restart",
        })
    }

    fn scene<'a>(
        fonts: &'a Fonts,
        power: &'a [PowerButton<'a>],
        message: &'a str,
        wall: Option<&'a (Pixmap, Pixmap)>,
        look: Look,
    ) -> Scene<'a> {
        Scene {
            fonts,
            user: "example",
            dots: 0,
            waiting: false,
            message,
            hint: true,
            time: "12:00".into(),
            date: "Wednesday, 23 December".into(),
            greeting: "Good morning,".into(),
            wall: wall.map(|w| &w.0),
            blurred: wall.map(|w| &w.1),
            avatar: None,
            initials: Some("E"),
            accent: (40, 160, 120, 255),
            power,
            drops: (0.0, 0.0),
            field_focus: false,
            look,
            characters: None,
            falling: false,
            evening: true,
        }
    }

    /// The lines of a part put together again as they were broken.
    fn whole(p: &Placed, part: Part) -> String {
        let mut text = String::new();
        for l in p.lines.iter().filter(|l| l.part == part) {
            if !text.is_empty() && !l.inside {
                text.push(' ');
            }
            text.push_str(&l.text);
        }
        text
    }

    fn width(fonts: &Fonts, p: &Placed, l: &Line) -> f32 {
        match l.part {
            Part::Title => draw::text_width(&fonts.bold, TITLE * p.size, &l.text),
            Part::Command => {
                l.text.split(' ').map(|w| draw::text_width(&fonts.regular, p.size, w) + SPACE * p.size).sum::<f32>() - SPACE * p.size
            }
            _ => draw::text_width(&fonts.regular, p.size, &l.text),
        }
    }

    /// The box `n` over a login screen w x h whose design is `design_h` high: all of it is where it can be read.
    fn check(fonts: &Fonts, n: &Notice, p: &Placed, (w, h): (f32, f32), design_h: f32, look: &Look, what: &str) {
        let (x, y, bw, bh) = p.rect;
        let k = power_scale(look);
        // the ring around the button that has the keyboard reaches 6.5 pixels out
        let buttons = design_h - (design::POWER_MARGIN + design::POWER_H) * k - 6.5;
        assert!(x >= 0.0 && y >= 0.0 && x + bw <= w && y + bh <= buttons, "{what}: {:?} above {buttons}", p.rect);
        assert!((x + bw / 2.0 - w / 2.0).abs() <= 1.0, "{what}: {:?} in the middle", p.rect);
        assert!((y - (buttons - (y + bh))).abs() <= 14.0 * k, "{what}: {:?} as far from the top as from the buttons at {buttons}", p.rect);
        // the size: the login screen's, never below 13 at 720 lines
        let (usual, least) = (16.0 * (h / 720.0).max(1.0), 13.0 * (h / 720.0).max(1.0));
        assert!(p.size <= usual * look.text + 0.01 && p.size >= least - 0.01, "{what}: size {}", p.size);
        // each line inside, one under the other, title first
        let mut above = y;
        for l in &p.lines {
            let half = p.size * if l.part == Part::Title { TITLE } else { 1.0 } / 2.0;
            assert!(l.x >= x + 0.5 * p.size && l.x + width(fonts, p, l) <= x + bw - 0.5 * p.size + 0.5, "{what}: {l:?} in {:?}", p.rect);
            assert!(l.cy - half >= above - 0.5 && l.cy + half <= y + bh, "{what}: {l:?} under {above}, in {:?}", p.rect);
            above = l.cy + half;
        }
        let order: Vec<u8> = p.lines.iter().map(|l| l.part as u8).collect();
        assert!(order.is_sorted(), "{what}: {order:?}");
        // whole, and only the text may be cut, in the smallest size
        assert_eq!(whole(p, Part::Title), n.title, "{what}");
        assert_eq!(whole(p, Part::Command), n.command, "{what}");
        assert_eq!(whole(p, Part::Repair), if n.command.is_empty() { "" } else { REPAIR }, "{what}");
        assert_eq!(whole(p, Part::Answer), n.answer, "{what}");
        let text = whole(p, Part::Text);
        if text != n.text {
            assert!((p.size - least).abs() < 0.01, "{what}: cut at size {}", p.size);
            let kept = text.strip_suffix('\u{2026}').unwrap_or_else(|| panic!("{what}: {text}"));
            let rest = n.text.strip_prefix(kept).unwrap_or_else(|| panic!("{what}: {text}"));
            assert!(!kept.is_empty() && !kept.ends_with([' ', '.', ',']), "{what}: {text}");
            assert!(rest.starts_with([' ', '.', ',']) || !n.text.contains(' '), "{what}: after a whole word: {kept}|{rest}");
        }
        // the command on a strip of its own; a line that begins with a new word is set in, so that it is no second command
        let command: Vec<&Line> = p.lines.iter().filter(|l| l.part == Part::Command).collect();
        assert_eq!(p.strip.is_some(), !command.is_empty(), "{what}");
        if let Some((sx, sy, sw, sh)) = p.strip {
            assert!(sx >= x && sx + sw <= x + bw && sy + sh <= y + bh, "{what}");
            // (the letters of what comes after it stay clear of it, however tight the box is)
            let after = p.lines.iter().find(|l| l.part == Part::Answer).map_or(y + bh, |l| l.cy - 0.85 * p.size);
            assert!(sy + sh <= after, "{what}: the strip {:?} too near to what comes at {after}", p.strip);
            for l in &command {
                assert!(l.x > sx && l.x + width(fonts, p, l) < sx + sw && l.cy > sy && l.cy < sy + sh, "{what}: {l:?} on {:?}", p.strip);
                assert_eq!(l.x > command[0].x, *l != command[0] && !l.inside, "{what}: {l:?}");
            }
            // no word of it is broken that a smaller size or a wider box would hold
            if command.iter().any(|l| l.inside) {
                let longest = n.command.split(' ').map(|c| draw::text_width(&fonts.regular, 1.0, c)).fold(0.0, f32::max);
                let room = (w - 2.0 * MARGIN) / least - LEFT - RIGHT - 2.0 * STRIP.0;
                assert!((p.size - least).abs() < 0.01 && longest > room, "{what}: {longest} in {room}");
            }
        }
    }

    #[test]
    fn a_line_breaks_between_words_and_only_a_word_longer_than_it_where_it_ends() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let lines = |part, text: &str, width| -> Vec<String> {
            let lines = Measured::new(&fonts, part, text).lines(width);
            assert!(lines.iter().all(|l| l.wide + l.set_in <= width || l.text.chars().count() == 1), "{lines:?}");
            let mark = |l: Line| [if l.inside { "+" } else { "" }, if l.set_in > 0.0 { "> " } else { "" }, &l.text].concat();
            lines.into_iter().map(mark).collect()
        };
        let wide = |text: &str| draw::text_width(&fonts.regular, 1.0, text) + 0.001;
        assert_eq!(lines(Part::Text, "one two three", 99.0), ["one two three"]);
        assert_eq!(lines(Part::Text, "one two three", wide("one two")), ["one two", "three"], "a line that is just full");
        assert_eq!(lines(Part::Text, "one two three", wide("one tw")), ["one", "two", "three"]);
        assert_eq!(lines(Part::Text, "a mmmmmmmm b", wide("mmm")), ["a", "mmm", "+mmm", "+mm", "b"]);
        assert_eq!(lines(Part::Text, "mm", 0.0), ["m", "+m"], "one letter at least");
        assert!(lines(Part::Text, "", 9.0).is_empty());
        // of the command: another word is set in, the rest of a word is not
        let two = wide("run0") + SPACE + wide("repair");
        assert_eq!(lines(Part::Command, "run0 repair --all", two), ["run0 repair", "> --all"]);
        let broken = lines(Part::Command, "run0 mmmmmmmmmmmmmmmm", SET_IN + wide("mmm"));
        assert_eq!(broken[..2], ["run0", "> mmm"]);
        assert!(broken[2].starts_with("+mmm"), "{broken:?}");
    }

    #[test]
    fn a_text_is_cut_after_a_whole_word() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let wide = |text: &str| draw::text_width(&fonts.regular, 1.0, text);
        let cut = |text: &str, width: f32| {
            let mut line = Measured::new(&fonts, Part::Text, text).lines(99.0).remove(0);
            shorten(&mut line, &fonts.regular, width);
            assert!(line.wide <= width && line.wide == wide(&line.text), "{line:?}");
            line.text
        };
        assert_eq!(cut("one two three", 99.0), "one two three\u{2026}");
        assert_eq!(cut("one two three", wide("one two three")), "one two\u{2026}", "no room for the dots: a word less");
        assert_eq!(cut("one two. three", wide("one two. three")), "one two\u{2026}", "no full stop before them");
        // only of a word that is longer than a line, letters
        let short = cut("mmmmmmmm", wide("mmmmmmmm"));
        assert!(short.starts_with("mmmmm") && short.ends_with("m\u{2026}"), "{short}");
    }

    /// The box is in the colour of the lists in every colour scheme, and nothing of the screen shines through.
    #[test]
    fn the_box_has_the_colour_scheme_s_ground() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        for scheme in &yggdrasil_conf::scheme::SCHEMES {
            let look = Look { tones: design::Tones::of(scheme), ..Look::default() };
            let (s, mut pix) = (scene(&fonts, &[], "", None, look), Pixmap::new(1280, 720).unwrap());
            let p = layout(&fonts, &hold(), 1280.0, 720.0, 720.0, &look);
            draw(&mut pix, &s, &hold(), &p);
            let at = pix.pixel((p.rect.0 + p.rect.2 - 5.0) as u32, (p.rect.1 + p.rect.3 / 2.0) as u32).unwrap();
            assert_eq!((at.red(), at.green(), at.blue(), at.alpha()), look.tones.list, "{}", scheme.id);
        }
    }

    /// The real notes on a big screen: as big as the rest of the login screen, and on a small one with the keyboard as big as fits.
    #[test]
    fn the_box_grows_with_the_text_and_gets_smaller_only_where_it_does_not_fit() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        for n in real().iter().chain([&hold()]) {
            let size = |w: f32, h: f32, design_h: f32, text: f32| {
                layout(&fonts, n, w, h, design_h, &Look { text, high_contrast: false, ..Look::default() }).size
            };
            for (text, big) in [(1.0, 24.0), (1.5, 36.0), (2.5, 60.0)] {
                assert_eq!(size(1920.0, 1080.0, 1080.0, text), big, "{} times the text: {n:?}", text);
            }
            let small = size(1024.0, 600.0, 330.0, 2.5);
            let least = if n.broken { 13.0 } else { 35.0 };
            assert!((least..=40.0).contains(&small) && (small < 40.0 || !n.broken), "{small}: {n:?}");
        }
    }

    /// The boxes as they are drawn, each over a login screen of its own, in every design at once.
    #[test]
    fn the_box_fits_between_the_top_and_the_power_buttons_in_every_design() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let (fonts, all) = (&fonts, &all());
        let cut = &std::sync::Mutex::new(std::collections::BTreeSet::new());
        std::thread::scope(|scope| {
            for (i, (_, d)) in ALL.into_iter().enumerate() {
                scope.spawn(move || {
                    let mut drawn = all.iter().cycle().skip(i * 3);
                    for look in looks() {
                        for (w, h) in SCREENS {
                            for kb in [osk::Keyboard::default(), osk::Keyboard { shown: true, ..Default::default() }] {
                                let mut pix = Pixmap::new(w, h).unwrap();
                                let power = power(true);
                                let s = scene(fonts, &power, "", None, look);
                                let hits = paint_all(d, &mut pix, &s, &kb);
                                let labels = power.map(|b| b.says());
                                let buttons = power_layout(fonts, w as f32, hits.design_h, &labels, power_scale(&look));
                                let placed = |name: &str, n: &Notice| {
                                    let what = format!("{name}, {d:?} {look:?} {w}x{h} keyboard {}", kb.shown);
                                    let p = layout(fonts, n, w as f32, h as f32, hits.design_h, &look);
                                    check(fonts, n, &p, (w as f32, h as f32), hits.design_h, &look, &what);
                                    let below = |r: &Rect| p.rect.1 + p.rect.3 <= r.1;
                                    assert!(buttons.iter().all(below) && hits.keys.iter().all(|k| below(&k.rect)), "{what}");
                                    p
                                };
                                for (name, n) in all {
                                    if whole(&placed(name, n), Part::Text) != n.text {
                                        cut.lock().unwrap().insert(*name);
                                    }
                                }
                                // one of them drawn, which changes nothing beside it
                                let (name, n) = drawn.next().unwrap();
                                let (p, before) = (placed(name, n), pix.clone());
                                draw(&mut pix, &s, n, &p);
                                let (x, y, bw, bh) = p.rect;
                                let (left, right) = (4 * x as usize, 4 * (x + bw) as usize);
                                let row = 4 * w as usize;
                                for (i, (now, was)) in pix.data().chunks(row).zip(before.data().chunks(row)).enumerate() {
                                    let out = !(y as usize..(y + bh) as usize).contains(&i);
                                    let same = now[..left] == was[..left] && now[right..] == was[right..] && (!out || now == was);
                                    assert!(same, "{name}, {d:?} {look:?} {w}x{h}: row {i} beside {:?}", p.rect);
                                }
                                // nothing shines through: over white it is the same, but for its round corners
                                let mut white = Pixmap::new(w, h).unwrap();
                                white.fill(tiny_skia::Color::WHITE);
                                draw(&mut white, &s, n, &p);
                                let round = p.size as usize;
                                let (from, to) = (left + 4 * round, right - 4 * round);
                                for i in y as usize + round..(y + bh) as usize - round {
                                    let (over, was) = (&white.data()[i * row..][from..to], &pix.data()[i * row..][from..to]);
                                    assert!(over == was, "{name}, {d:?} {look:?} {w}x{h}: something shines through in row {i}");
                                }
                                // the words are there, each line as wide as it was measured
                                for l in &p.lines {
                                    let em = (l.part.size() * p.size) as u32;
                                    let (from, to, cy) = (l.x as u32, (l.x + l.wide * p.size) as u32, l.cy as u32);
                                    let inked = |&x: &u32| (cy - em / 2..cy + em / 2).any(|y| pix.pixel(x, y).unwrap().red() > 80);
                                    let ends = ((from..to).find(inked), (from..to).rev().find(inked));
                                    let there = matches!(ends, (Some(a), Some(b)) if a <= from + em && b + em >= to);
                                    assert!(there, "{name}, {d:?} {look:?} {w}x{h}: {ends:?} of {from} to {to} is drawn of {l:?}");
                                }
                                let edge = pix.pixel((x + (0.65 * p.size).round()) as u32 + 1, (y + bh / 2.0) as u32).unwrap();
                                let accent = design::readable_on_black(s.accent);
                                let want = match (n.broken, look.high_contrast) {
                                    (true, false) => AMBER,
                                    (true, true) => BRIGHT_AMBER,
                                    (false, false) => s.accent,
                                    (false, true) => accent,
                                };
                                assert_eq!((edge.red(), edge.green(), edge.blue(), 255), want, "{name}: its edge");
                            }
                        }
                    }
                });
            }
        });
        let cut = cut.lock().unwrap();
        assert!(cut.contains("longest") && !cut.contains("real") && !cut.contains("hold"), "whose text is cut somewhere: {cut:?}");
    }

    /// YGGDRASIL_TEST_SHOTS=DIR: what a note and a hold look like, in every design, on a big screen and on a small one with the
    /// biggest text; and in high contrast, and over the keyboard.
    #[test]
    fn pictures() {
        let (Some(dir), Some(fonts)) = (std::env::var_os("YGGDRASIL_TEST_SHOTS"), Fonts::load()) else { return };
        let dir = std::path::PathBuf::from(dir);
        let shot = |name: String, d: design::Design, (w, h): (u32, u32), look: Look, shown: bool, n: &Notice| {
            // a made-up wallpaper: an evening sky
            let mut wall = Pixmap::new(w, h).unwrap();
            for (i, p) in wall.pixels_mut().iter_mut().enumerate() {
                let (x, y) = ((i as u32 % w) as f32 / w as f32, (i as u32 / w) as f32 / h as f32);
                let part = |from: f32, to: f32| (from + (to - from) * (0.75 * y + 0.25 * x)) as u8;
                *p = tiny_skia::PremultipliedColorU8::from_rgba(part(46.0, 214.0), part(58.0, 122.0), part(120.0, 96.0), 255).unwrap();
            }
            let wall = design::blur(&wall).map(|blurred| (wall, blurred));
            let power = power(n.broken);
            let s = scene(&fonts, &power, "", wall.as_ref(), look);
            let mut pix = Pixmap::new(w, h).unwrap();
            let hits = paint_all(d, &mut pix, &s, &osk::Keyboard { shown, ..Default::default() });
            draw(&mut pix, &s, n, &layout(&fonts, n, w as f32, h as f32, hits.design_h, &look));
            pix.save_png(dir.join(format!("{name}.png"))).unwrap();
        };
        let (big, small, note, hold) = ((1920, 1080), (1024, 600), &real()[0], &hold());
        let (usual, large) = (Look::default(), Look { text: 2.5, high_contrast: false, ..Look::default() });
        for (name, d) in ALL {
            for (what, n) in [("note", note), ("hold", hold)] {
                shot(format!("{name}-{what}-1920x1080"), d, big, usual, false, n);
                shot(format!("{name}-{what}-1024x600-large-text"), d, small, large, false, n);
            }
        }
        shot(
            "split-note-1920x1080-high-contrast".into(),
            design::Design::Split,
            big,
            Look { text: 1.0, high_contrast: true, ..Look::default() },
            false,
            note,
        );
        shot(
            "split-hold-1280x720-high-contrast".into(),
            design::Design::Split,
            (1280, 720),
            Look { text: 1.5, high_contrast: true, ..Look::default() },
            false,
            hold,
        );
        shot("classic-note-1920x1080-keyboard".into(), design::Design::Classic, big, usual, true, note);
        shot("split-note-1024x600-large-text-keyboard".into(), design::Design::Split, small, large, true, note);
        let long = all().into_iter().find(|n| n.0 == "longest").unwrap().1;
        shot("zen-longest-note-1024x600-large-text-keyboard".into(), design::Design::Zen, small, large, true, &long);
        shot("zen-longest-note-1920x1080".into(), design::Design::Zen, big, usual, false, &long);
    }
}
