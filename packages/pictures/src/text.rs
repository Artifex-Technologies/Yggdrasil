//! The words in the picture: found by yggdrasil-words on this computer, marked in the window, chosen as in any text, and copied.

use crate::reader::Picture;
use crate::view::View;
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Instant;
use yggdrasil_ui::theme::Palette;
use yggdrasil_words::{turn, GrayImage, Word};

/// More pixels than this are not looked at: a smaller copy of the picture is. (An 8K screen has 33 million, a photo is read at 12 at most.)
const MOST: u64 = 34_000_000;

/// Reads every word of a picture; asked whether to go on, it ends with false.
pub type Find = fn(GrayImage, &str, &(dyn Fn() -> bool + Sync)) -> Result<Vec<Word>, String>;

/// Takes text to the clipboard.
pub type Copy = dyn Fn(&str) -> Result<(), String> + Send + Sync;

/// What reads the words, and what takes them. (The tests have their own.)
#[derive(Clone)]
pub struct Reader {
    pub languages: String,
    pub find: Find,
    /// Puts text on the clipboard; called on a thread of its own, as it can take a moment.
    pub copy: Arc<Copy>,
}

impl Reader {
    /// None: Tesseract or a language for it is not installed.
    pub fn here() -> Option<Reader> {
        yggdrasil_words::ready().map(|languages| Reader {
            languages,
            find: yggdrasil_words::find,
            copy: Arc::new(crate::picker::copy_text),
        })
    }
}

/// A picture whose words are being looked for. Dropped, the looking ends.
pub struct Finding {
    found: Receiver<Result<Vec<Word>, String>>,
    ended: Arc<AtomicBool>,
    turns: u8,
    pub since: Instant,
}

impl Drop for Finding {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

impl Finding {
    /// Reads picture FRAME of PIC, turned as VIEW shows it: words that lie on their side are no words to Tesseract.
    pub fn start(reader: &Reader, pic: &Picture, frame: usize, view: &View, done: impl Fn() + Send + 'static) -> Finding {
        let small = |p: &&crate::decode::Pixels| p.w as u64 * p.h as u64 <= MOST;
        let pixels = match pic.made.frames.get(frame) {
            Some(f) => f.pixels,
            None => *pic.made.levels.iter().find(small).unwrap_or(&pic.made.levels[pic.made.levels.len() - 1]),
        };
        let pixels = pic.shared(&pixels);
        let (reader, turns, ended) = (reader.clone(), view.turns, Arc::new(AtomicBool::new(false)));
        let ((tx, found), stop) = (channel(), ended.clone());
        std::thread::spawn(move || {
            let wanted = || !stop.load(Ordering::Relaxed);
            if !wanted() {
                return;
            }
            let gray = yggdrasil_words::gray_of_rgba(pixels.pixels(), pixels.w, pixels.h, MOST);
            drop(pixels);
            let gray = match turns {
                0 => gray,
                1 => turn::rotate90(&gray),
                2 => turn::rotate180(&gray),
                _ => turn::rotate270(&gray),
            };
            let _ = tx.send((reader.find)(gray, &reader.languages, &wanted));
            done();
        });
        Finding { found, ended, turns, since: Instant::now() }
    }

    pub fn done(&self) -> Option<Result<Text, String>> {
        Some(self.found.try_recv().ok()?.map(|words| Text::of(words, self.turns)))
    }
}

/// The words of the picture in the window, and which of them are chosen.
pub struct Text {
    words: Vec<Word>,
    /// Where each is in the picture as it is stored (0 to 1 each way): the word alone, and with the blank up to the next one of its line.
    at: Vec<(Rect, Rect)>,
    /// From which word to which: where the choosing began, and where it is now.
    chosen: Option<(usize, usize)>,
    /// The pointer is choosing; with what was chosen before.
    held: Option<Option<(usize, usize)>>,
}

/// How many words there are, and how many of them are chosen.
pub fn counted(chosen: usize, of: usize) -> String {
    let words = if of == 1 { "1 word".to_string() } else { format!("{of} words") };
    if chosen == 0 {
        words
    } else {
        format!("{chosen} of {words}")
    }
}

/// A way with the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Word(isize),
    Line(isize),
}

impl Text {
    fn of(words: Vec<Word>, turns: u8) -> Text {
        // (the places are those of the turned picture)
        let view = View::turned_by(turns);
        let whole = Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.0));
        let stored = |r: [f32; 4]| {
            Rect::from_two_pos(view.in_picture(pos2(r[0], r[1]), whole).to_pos2(), view.in_picture(pos2(r[2], r[3]), whole).to_pos2())
        };
        let place = |(i, w): (usize, &Word)| {
            let mut joined = w.at;
            if let Some(next) = words.get(i + 1).filter(|n| n.line == w.line) {
                // (a line that is read from the right goes on at the left)
                if next.at[0] >= w.at[2] {
                    joined[2] = next.at[0];
                } else if next.at[2] <= w.at[0] {
                    joined[0] = next.at[2];
                }
            }
            (stored(w.at), stored(joined))
        };
        let at = words.iter().enumerate().map(place).collect();
        Text { words, at, chosen: None, held: None }
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    fn range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        self.chosen.map(|(a, b)| a.min(b)..=a.max(b))
    }

    pub fn count(&self) -> usize {
        self.range().map_or(0, |r| r.count())
    }

    /// What is chosen, or everything when nothing is.
    pub fn text(&self) -> String {
        yggdrasil_words::text_of(self.range().map_or(&self.words[..], |r| &self.words[r]))
    }

    pub fn all(&mut self) {
        self.chosen = (!self.words.is_empty()).then(|| (0, self.words.len() - 1));
    }

    pub fn none(&mut self) {
        self.chosen = None;
    }

    /// One end of what is chosen goes to the word at I, and with ANEW the other one too.
    pub fn to(&mut self, i: usize, anew: bool) {
        self.chosen = Some((self.chosen.filter(|_| !anew).map_or(i, |c| c.0), i));
    }

    /// The pointer goes over the words from the one at I on, and chooses until it is let go.
    pub fn hold(&mut self, i: usize, anew: bool) {
        self.held = Some(self.chosen);
        self.to(i, anew);
    }

    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    pub fn let_go(&mut self) {
        self.held = None;
    }

    /// It was no choosing: what was chosen before is chosen again.
    pub fn take_back(&mut self) {
        if let Some(before) = self.held.take() {
            self.chosen = before;
        }
    }

    /// The word that the choosing is at, as a screen reader says it.
    pub fn last(&self) -> Option<&str> {
        self.chosen.map(|(_, i)| self.words[i].text.as_str())
    }

    /// The whole line of the word at I.
    pub fn line(&mut self, i: usize) {
        let of = self.words[i].line;
        let first = self.words.iter().position(|w| w.line == of).unwrap_or(i);
        self.chosen = Some((first, self.words.iter().rposition(|w| w.line == of).unwrap_or(i)));
    }

    pub fn go(&mut self, way: Way) {
        let last = self.words.len() - 1;
        let Some((_, at)) = self.chosen else {
            // (the first step takes the first word, or the last one)
            let back = matches!(way, Way::Word(by) | Way::Line(by) if by < 0);
            return self.to(if back { last } else { 0 }, true);
        };
        let to = match way {
            Way::Word(by) => at.saturating_add_signed(by).min(last),
            Way::Line(by) => {
                let (line, middle) = (self.words[at].line, |w: &Word| (w.at[0] + w.at[2]) / 2.0);
                let next = line.saturating_add_signed(by);
                let off = |i: &usize| ((middle(&self.words[*i]) - middle(&self.words[at])).abs() * 10_000.0) as u32;
                let there = (0..=last).filter(|i| self.words[*i].line == next).min_by_key(off);
                there.unwrap_or(if by < 0 { 0 } else { last })
            }
        };
        self.to(to, false);
    }

    /// A place of the picture on the screen, in points, when the turned picture is at PLACE.
    fn on_screen(view: &View, r: Rect, place: Rect) -> Rect {
        Rect::from_two_pos(view.on_screen(r.min.to_vec2(), place), view.on_screen(r.max.to_vec2(), place))
    }

    /// The word at POS, with a little room for a finger. PLACE as for `paint`.
    pub fn at(&self, pos: Pos2, view: &View, place: Rect) -> Option<usize> {
        let off = |i: usize| Self::on_screen(view, self.at[i].1, place).distance_to_pos(pos);
        (0..self.at.len()).filter(|i| off(*i) <= 3.0).min_by(|a, b| off(*a).total_cmp(&off(*b)))
    }

    /// The word that is nearest to POS: one beside it in the same line rather than one above.
    pub fn nearest(&self, pos: Pos2, view: &View, place: Rect) -> Option<usize> {
        let upright = view.turns.is_multiple_of(2);
        let off = |i: usize| {
            let r = Self::on_screen(view, self.at[i].0, place);
            let d = vec2((r.left() - pos.x).max(pos.x - r.right()).max(0.0), (r.top() - pos.y).max(pos.y - r.bottom()).max(0.0));
            // (as the words lay when they were read; a picture that was turned since then has its lines the other way)
            if upright == self.level() {
                d.x + 8.0 * d.y
            } else {
                8.0 * d.x + d.y
            }
        };
        (0..self.at.len()).min_by(|a, b| off(*a).total_cmp(&off(*b)))
    }

    /// Whether the lines go from side to side in the picture as it is stored.
    fn level(&self) -> bool {
        let wide = self.at.iter().zip(&self.words).filter(|((r, _), w)| (r.width() - (w.at[2] - w.at[0])).abs() < 1e-4).count();
        wide * 2 >= self.at.len()
    }

    /// Marks the words. PLACE: where the turned picture is, in points.
    pub fn paint(&self, p: &egui::Painter, view: &View, place: Rect, pal: &Palette) {
        let clip = p.clip_rect();
        let chosen = self.range();
        let is = |i: usize| chosen.as_ref().is_some_and(|r| r.contains(&i));
        let (faint, strong) = (pal.accent.gamma_multiply(0.18), pal.accent.gamma_multiply(0.45));
        for (i, (alone, joined)) in self.at.iter().enumerate() {
            let goes_on = is(i) && is(i + 1);
            let r = Self::on_screen(view, if goes_on { *joined } else { *alone }, place);
            if !r.intersects(clip) {
                continue;
            }
            let r = if goes_on { r } else { r.expand(1.0) };
            p.rect_filled(r, if goes_on { 0.0 } else { 3.0 }, if is(i) { strong } else { faint });
            if pal.high_contrast {
                p.rect_stroke(r, 0.0, Stroke::new(if is(i) { 2.0 } else { 1.0 }, Color32::WHITE), StrokeKind::Outside);
                p.rect_stroke(r.expand(1.0), 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
            }
        }
    }
}
